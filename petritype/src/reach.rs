//! An input arc's reach: the places of the nets its tokens carry that its
//! transition function changes, each with what the function puts there and
//! what it removes ([`Reach`], [`Removal`]).

use std::fmt;

use crate::arc::{AtMost, Declared, Exact, OutputCount};

/// One place of the nets an input arc's tokens carry that its transition
/// function changes: an entry of the arc's
/// [`reaching`](crate::TakeArc::reaching), by the place's name in those
/// nets, with what the transition function puts there and what it removes.
///
/// A transition function changes only the places its arc reaches, whether
/// the carried net is exposed or encapsulated: a put, a removal, a token
/// moved in. An encapsulated net is reached only at its ports. Reading
/// needs no reach.
///
/// What the transition function puts is declared in an output arc's words,
/// and each method sets one part of it, a later call replacing an earlier
/// one: an exact count ([`count`](Reach::count),
/// [`as_many_as`](Reach::as_many_as)), or a range from a least
/// ([`at_least`](Reach::at_least), 0 unless given) to a most
/// ([`at_most`](Reach::at_most), [`at_most_any`](Reach::at_most_any),
/// [`at_most_as_many_as`](Reach::at_most_as_many_as); any where a least is
/// given alone), and whether the transition function moves in the tokens an
/// input arc took ([`passing_on`](Reach::passing_on)). What it removes is
/// declared in an input arc's words: an exact number
/// ([`removes`](Reach::removes)), or a range from a least
/// ([`removes_at_least`](Reach::removes_at_least), 0 unless given) to a
/// most ([`removes_at_most`](Reach::removes_at_most),
/// [`removes_at_most_any`](Reach::removes_at_most_any); any where a least
/// is given alone). The numbers count for each net the arc takes that has
/// the place.
///
/// A name alone puts any number of new tokens there, none included, and
/// removes none. An entry that states no removal lets the transition
/// function remove nothing there, and one that states a removal and no put
/// lets it put nothing there: a removal the entry does not allow, or a put,
/// is refused as it is made and fails the firing. A token whose net holds,
/// at a place an entry removes from, fewer tokens the transition function
/// may remove than the entry's least is passed over, as one the arc's
/// filter refuses: a token read by a firing of that net may not be removed,
/// and one such a firing took is not there.
///
/// A place with a [capacity](crate::NetBuilder::capacity) needs a most for
/// what the transition function puts there, a number or as many as an input
/// arc took, or a removal alone: each firing reserves there, when it takes
/// the token, that most less the least it removes, never below 0, and a
/// token whose net has not that room is passed over. So the token at a full
/// place of capacity 1 is swapped in one firing by an entry that puts 1 and
/// removes 1: the transition function removes first, since a put that would
/// take the place over its capacity as it is made is refused. A net that
/// arrives in a place an arc with no such most takes from, and that has the
/// place with a capacity, is refused
/// ([`NetError::ReachWithoutMost`](crate::NetError::ReachWithoutMost)); at
/// a port of a subnet, the arcs of the net around that take from it through
/// its window are asked too, whichever net it arrives by.
///
/// A name turns into a `Reach` that declares no number, so `reaching` takes
/// names and `Reach`es alike:
///
/// ```
/// use petritype::{Lent, Net, NetBuilder, Reach, Removal, TakeArc};
///
/// let mut b = NetBuilder::new();
/// let seats = b.place::<String>("Seats");
/// b.port(seats);
/// b.capacity(seats, 4);
/// let notes = b.place::<String>("Notes");
/// b.port(notes);
/// let bus = b.build()?;
///
/// let mut b = NetBuilder::new();
/// let queue = b.place::<String>("Queue");
/// let stop = b.place_nested::<Net>("Stop");
/// let gone = b.place_nested::<Net>("Gone");
/// b.seed(queue, ["Ada".to_owned()]);
/// b.seed(stop, [bus]);
/// b.transition(
///     "Board",
///     (
///         TakeArc::new(queue).named("rider"),
///         TakeArc::new(stop)
///             .reaching([
///                 Reach::new("Seats").passing_on("rider"),
///                 "Notes".into(),
///                 Reach::new("Log").removes_at_most(2),
///             ])
///             .named("bus"),
///     ),
///     (gone.named("bus").passing_on("bus"),),
///     |rider: Lent<String>, bus: Lent<Net>| {
///         let seats = bus.place_ref::<String>("Seats").expect("a bus has seats");
///         bus.net().put_lent(seats, rider)?;
///         Ok::<_, petritype::NetError>((bus.pass_on(),))
///     },
/// );
/// let net = b.build()?;
/// let (_, board) = net.transitions().next().expect("one transition");
/// assert_eq!(board.reaches[1][0].allows(1), (1, Some(1)), "exactly the rider");
/// assert_eq!(board.reaches[1][1].allows(1), (0, None), "any number of notes");
/// assert_eq!(board.reaches[1][2].allows(1), (0, Some(0)), "no put into the log");
/// assert_eq!(
///     board.reaches[1][2].removes,
///     Some(Removal::Range { at_least: 0, at_most: Some(2) }),
///     "up to two removed from it"
/// );
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
///
/// With the `serde` feature it is `Serialize`: a name alone as the name, and
/// otherwise its fields by name, `count`, `passes_on` and `removes` only
/// where set: `{"place": "Seats", "count": {"at_least": 0, "at_most": 4}}`,
/// `{"place": "Log", "removes": {"at_least": 0, "at_most": 2}}`.
#[derive(Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Reach {
    /// The place, by its name in the nets the arc's tokens carry.
    pub place: String,
    /// How many tokens the transition function puts there each firing, in
    /// each net taken that has the place, as an output arc's
    /// [`OutputCount`]; `None` for a reach that declares no number, which
    /// puts any number where it states no removal and none where it states
    /// one. [`allows`](Reach::allows) reads it.
    pub count: Option<OutputCount>,
    /// The input arc whose tokens the transition function moves there, as
    /// declared with [`passing_on`](Reach::passing_on): every token it
    /// moves there is one that arc took. `None` for a reach of new tokens.
    pub passes_on: Option<String>,
    /// How many tokens the transition function removes there each firing,
    /// in each net taken that has the place; `None` for a reach that states
    /// no removal, which lets the function remove none there.
    pub removes: Option<Removal>,
    /// What was written of what the transition function puts, for the
    /// build's checks.
    declared: Declared,
    /// What was written of what the transition function removes, for the
    /// build's checks.
    declared_removal: DeclaredRemoval,
}

/// How many tokens a transition function removes from a place of a net its
/// token carries, each firing, as an entry of its arc's reach states it in
/// an input arc's words: [`Reach::removes`]. Counted in each net the arc
/// takes that has the place.
///
/// [`Display`](fmt::Display) writes it in a drawing's words: `2`, `0..2`,
/// `1..any`.
///
/// With the `serde` feature it is `Serialize` as a number for an exact
/// removal and a range otherwise, `{"at_least": 1, "at_most": "any"}`.
///
/// `#[non_exhaustive]`: a removal may come to be stated otherwise.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Removal {
    /// Exactly this many, 1 or more: [`Reach::removes`].
    Exactly(u32),
    /// From a least to a most: [`Reach::removes_at_least`], 0 unless
    /// stated, with [`Reach::removes_at_most`], 1 or more, or
    /// [`Reach::removes_at_most_any`], `None`, which a least stated alone
    /// has too.
    Range {
        /// The fewest tokens the transition function removes.
        at_least: u32,
        /// The most, `None` for any number.
        at_most: Option<u32>,
    },
}

impl Removal {
    /// The least and the most tokens the transition function may remove,
    /// the most `None` for any number.
    ///
    /// ```
    /// use petritype::Removal;
    ///
    /// assert_eq!(Removal::Exactly(1).allows(), (1, Some(1)));
    /// assert_eq!(Removal::Range { at_least: 1, at_most: None }.allows(), (1, None));
    /// ```
    pub fn allows(&self) -> (u32, Option<u32>) {
        match *self {
            Removal::Exactly(count) => (count, Some(count)),
            Removal::Range { at_least, at_most } => (at_least, at_most),
        }
    }

    /// The fewest tokens the transition function removes: what the tokens
    /// there must be at the firing's first moment, and what the room it
    /// reserves counts.
    pub(crate) fn least(&self) -> u32 {
        self.allows().0
    }

    /// What it removes, in words for a message: `exactly 1 token`,
    /// `0 to 2 tokens`, `1 or more tokens`.
    pub(crate) fn words(&self) -> String {
        let tokens = |n: u32| if n == 1 { "token" } else { "tokens" };
        match *self {
            Removal::Exactly(count) => format!("exactly {count} {}", tokens(count)),
            Removal::Range {
                at_least,
                at_most: Some(most),
            } => format!("{at_least} to {most} {}", tokens(most)),
            Removal::Range {
                at_least: 0,
                at_most: None,
            } => String::from("any number of tokens"),
            Removal::Range {
                at_least,
                at_most: None,
            } => format!("{at_least} or more tokens"),
        }
    }
}

impl fmt::Display for Removal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Removal::Exactly(count) => write!(f, "{count}"),
            Removal::Range {
                at_least,
                at_most: Some(most),
            } => write!(f, "{at_least}..{most}"),
            Removal::Range {
                at_least,
                at_most: None,
            } => write!(f, "{at_least}..any"),
        }
    }
}

#[cfg(feature = "serde")]
impl serde::Serialize for Removal {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        match *self {
            Removal::Exactly(count) => serializer.serialize_u32(count),
            Removal::Range { at_least, at_most } => {
                let mut map = serializer.serialize_map(Some(2))?;
                map.serialize_entry("at_least", &at_least)?;
                match at_most {
                    Some(most) => map.serialize_entry("at_most", &most)?,
                    None => map.serialize_entry("at_most", "any")?,
                }
                map.end()
            }
        }
    }
}

/// What a reach states of what the transition function removes, as written,
/// before the net is built checks it. Each method of [`Reach`] sets one
/// field, a later call replacing an earlier one.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub(crate) struct DeclaredRemoval {
    /// [`Reach::removes`].
    pub(crate) exactly: Option<u32>,
    /// [`Reach::removes_at_least`].
    pub(crate) at_least: Option<u32>,
    /// [`Reach::removes_at_most`], `Some(None)` for
    /// [`Reach::removes_at_most_any`].
    pub(crate) at_most: Option<Option<u32>>,
}

/// The removal a reach states, as the build makes it where it is valid: an
/// exact number; a range from a least, 0 unless stated, to a most, any
/// where none is stated; nothing, `None`.
pub(crate) fn declared_removal(declared: &DeclaredRemoval) -> Option<Removal> {
    match (declared.exactly, declared.at_least, declared.at_most) {
        (Some(count), ..) => Some(Removal::Exactly(count)),
        (None, None, None) => None,
        (None, least, most) => Some(Removal::Range {
            at_least: least.unwrap_or(0),
            at_most: most.flatten(),
        }),
    }
}

impl Reach {
    /// The place named `place` in the nets the arc's tokens carry, with
    /// nothing declared of what the transition function puts there.
    pub fn new(place: impl Into<String>) -> Reach {
        Reach {
            place: place.into(),
            count: None,
            passes_on: None,
            removes: None,
            declared: Declared::default(),
            declared_removal: DeclaredRemoval::default(),
        }
    }

    /// Exactly `count` tokens each firing, 1 or more. Without a least or a
    /// most.
    pub fn count(mut self, count: u32) -> Self {
        self.declared.count = Some(Exact::Number(count));
        self.resolved()
    }

    /// Exactly as many tokens each firing as the input arc named `arc`, of
    /// the same transition, took: one that takes. Without a least or a most.
    pub fn as_many_as(mut self, arc: impl Into<String>) -> Self {
        self.declared.count = Some(Exact::AsManyAs(arc.into()));
        self.resolved()
    }

    /// At least `least` tokens each firing; with no most declared, any
    /// number from it, or, passing on, as many as that arc took.
    pub fn at_least(mut self, least: u32) -> Self {
        self.declared.at_least = Some(least);
        self.resolved()
    }

    /// At most `most` tokens each firing, 1 or more, as on an output arc.
    /// An entry where the transition function puts nothing states only
    /// what it removes.
    pub fn at_most(mut self, most: u32) -> Self {
        self.declared.at_most = Some(AtMost::Number(most));
        self.resolved()
    }

    /// Any number of tokens each firing, from the least.
    pub fn at_most_any(mut self) -> Self {
        self.declared.at_most = Some(AtMost::Any);
        self.resolved()
    }

    /// At most as many tokens each firing as the input arc named `arc`, of
    /// the same transition, took: one that takes.
    pub fn at_most_as_many_as(mut self, arc: impl Into<String>) -> Self {
        self.declared.at_most = Some(AtMost::AsManyAs(arc.into()));
        self.resolved()
    }

    /// The tokens the transition function moves there are those the input
    /// arc named `arc`, of the same transition, took, moved in with
    /// [`CarriedNet::put_lent`](crate::CarriedNet::put_lent): one that
    /// takes. With nothing else declared, exactly as many as that arc took,
    /// all of them moved in. A token taken is moved into no place whose
    /// reach does not declare its arc, and a new token into none that does.
    pub fn passing_on(mut self, arc: impl Into<String>) -> Self {
        self.declared.passes_on = Some(arc.into());
        self.resolved()
    }

    /// The transition function removes exactly `count` tokens there each
    /// firing, 1 or more. Without a least or a most for what it removes.
    pub fn removes(mut self, count: u32) -> Self {
        self.declared_removal.exactly = Some(count);
        self.resolved()
    }

    /// The transition function removes at least `least` tokens there each
    /// firing; with no most stated, any number from it. A token whose net
    /// has fewer there that the function may remove is passed over.
    pub fn removes_at_least(mut self, least: u32) -> Self {
        self.declared_removal.at_least = Some(least);
        self.resolved()
    }

    /// The transition function removes at most `most` tokens there each
    /// firing, 1 or more, from the least.
    pub fn removes_at_most(mut self, most: u32) -> Self {
        self.declared_removal.at_most = Some(Some(most));
        self.resolved()
    }

    /// The transition function removes any number of tokens there each
    /// firing, from the least.
    pub fn removes_at_most_any(mut self) -> Self {
        self.declared_removal.at_most = Some(None);
        self.resolved()
    }

    /// The least and the most tokens the transition function may put there
    /// in a firing in which the input arc the count names took `took`, the
    /// most `None` for any number: [`OutputCount::allows`] of its count;
    /// `(0, None)` for a reach that declares no number and states no
    /// removal, and `(0, Some(0))` for one that states a removal alone.
    pub fn allows(&self, took: u32) -> (u32, Option<u32>) {
        match (&self.count, &self.removes) {
            (Some(count), _) => count.allows(took),
            (None, None) => (0, None),
            (None, Some(_)) => (0, Some(0)),
        }
    }

    /// What was written of what the transition function puts, as the build
    /// checks it.
    pub(crate) fn declared(&self) -> &Declared {
        &self.declared
    }

    /// What was written of what the transition function removes, as the
    /// build checks it.
    pub(crate) fn declared_removal(&self) -> &DeclaredRemoval {
        &self.declared_removal
    }

    /// Whether it declares nothing of what the transition function puts.
    pub(crate) fn puts_unstated(&self) -> bool {
        self.declared == Declared::default()
    }

    /// The fewest tokens the transition function removes there, 0 for a
    /// reach that states no removal.
    pub(crate) fn removes_least(&self) -> u32 {
        self.removes.as_ref().map_or(0, Removal::least)
    }

    /// The public fields worked out again from what is declared, as the
    /// build reads it where the declaration is valid.
    fn resolved(mut self) -> Self {
        self.count = declared_count(&self.declared);
        self.passes_on = self.declared.passes_on.clone();
        self.removes = declared_removal(&self.declared_removal);
        self
    }
}

/// The count a reach declares, as the build makes it: an exact count; a
/// range to a most; passing on alone, as many as that arc took, or from a
/// least to that; a least alone, to any; nothing, `None`.
pub(crate) fn declared_count(declared: &Declared) -> Option<OutputCount> {
    Some(
        match (&declared.count, &declared.at_most, &declared.passes_on) {
            (Some(Exact::Number(count)), _, _) => OutputCount::Exactly(*count),
            (Some(Exact::AsManyAs(arc)), _, _) => OutputCount::AsManyAs(arc.clone()),
            (None, Some(most), _) => OutputCount::Range {
                at_least: declared.at_least.unwrap_or(0),
                at_most: most.clone(),
            },
            (None, None, Some(passed)) => match declared.at_least {
                Some(least) => OutputCount::Range {
                    at_least: least,
                    at_most: AtMost::AsManyAs(passed.clone()),
                },
                None => OutputCount::AsManyAs(passed.clone()),
            },
            (None, None, None) => OutputCount::Range {
                at_least: declared.at_least?,
                at_most: AtMost::Any,
            },
        },
    )
}

/// An entry that declares no most, of the reach of an arc of the net around
/// a subnet that takes from one of the subnet's ports: kept by the subnet,
/// so that a net arriving at the port, by whichever net, is checked against
/// it as against an arc of the subnet's own
/// ([`Net::admit_reaching`](crate::Net::admit_reaching)).
#[derive(Debug, Clone)]
pub(crate) struct ReachedAround {
    /// The port, as a place of the subnet.
    pub(crate) port: crate::PlaceId,
    /// The transition of the net around, by name.
    pub(crate) transition: String,
    /// Its input arc that takes from the port, by name.
    pub(crate) arc: String,
    /// The place the entry names, in the nets the port's tokens carry.
    pub(crate) place: String,
    /// Whether the entry declares no most for what the function puts there.
    pub(crate) no_most: bool,
}

impl From<&str> for Reach {
    fn from(place: &str) -> Reach {
        Reach::new(place)
    }
}

impl From<String> for Reach {
    fn from(place: String) -> Reach {
        Reach::new(place)
    }
}

impl From<&String> for Reach {
    fn from(place: &String) -> Reach {
        Reach::new(place.as_str())
    }
}

impl fmt::Debug for Reach {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Reach")
            .field("place", &self.place)
            .field("count", &self.count)
            .field("passes_on", &self.passes_on)
            .field("removes", &self.removes)
            .finish()
    }
}

#[cfg(feature = "serde")]
impl serde::Serialize for Reach {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        if self.count.is_none() && self.passes_on.is_none() && self.removes.is_none() {
            return serializer.serialize_str(&self.place);
        }
        let fields = 1
            + usize::from(self.count.is_some())
            + usize::from(self.passes_on.is_some())
            + usize::from(self.removes.is_some());
        let mut map = serializer.serialize_map(Some(fields))?;
        map.serialize_entry("place", &self.place)?;
        if let Some(count) = &self.count {
            map.serialize_entry("count", count)?;
        }
        if let Some(passes_on) = &self.passes_on {
            map.serialize_entry("passes_on", passes_on)?;
        }
        if let Some(removes) = &self.removes {
            map.serialize_entry("removes", removes)?;
        }
        map.end()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reach_reads_its_number_as_an_output_arc_does() {
        assert_eq!(Reach::from("Notes").allows(3), (0, None));
        assert_eq!(Reach::new("Seats").at_most(4).allows(3), (0, Some(4)));
        assert_eq!(Reach::new("Seats").count(2).allows(3), (2, Some(2)));
        assert_eq!(Reach::new("Seats").at_least(1).allows(3), (1, None));
        assert_eq!(Reach::new("Bays").passing_on("bus").allows(1), (1, Some(1)));
        assert_eq!(
            Reach::new("Bays").passing_on("bus").at_least(0).count,
            Some(OutputCount::Range {
                at_least: 0,
                at_most: AtMost::AsManyAs("bus".into())
            })
        );
        assert!(Reach::from("Notes").puts_unstated());
        assert!(!Reach::new("Notes").at_most_any().puts_unstated());
    }

    #[test]
    fn a_reach_reads_its_removal_as_an_input_arc_s_words() {
        assert_eq!(Reach::from("Log").removes, None);
        assert_eq!(
            Reach::new("Log").removes(2).removes,
            Some(Removal::Exactly(2))
        );
        let range = |at_least, at_most| Some(Removal::Range { at_least, at_most });
        assert_eq!(
            Reach::new("Log").removes_at_least(1).removes,
            range(1, None)
        );
        assert_eq!(
            Reach::new("Log").removes_at_most(2).removes,
            range(0, Some(2))
        );
        assert_eq!(
            Reach::new("Log").removes_at_most_any().removes,
            range(0, None)
        );
        assert_eq!(
            Reach::new("Log")
                .removes_at_least(1)
                .removes_at_most(3)
                .removes,
            range(1, Some(3))
        );
        // A removal alone puts nothing; with a put stated, the put stands.
        assert_eq!(Reach::new("Log").removes(1).allows(1), (0, Some(0)));
        assert_eq!(
            Reach::new("Log").removes(1).count(1).allows(1),
            (1, Some(1))
        );
        assert!(Reach::new("Log").removes(1).puts_unstated());
        assert_eq!(Reach::new("Log").removes(1).removes_least(), 1);
        assert_eq!(Reach::from("Log").removes_least(), 0);
        assert_eq!(Removal::Exactly(1).to_string(), "1");
        assert_eq!(range(0, Some(2)).unwrap().to_string(), "0..2");
        assert_eq!(range(1, None).unwrap().to_string(), "1..any");
    }
}
