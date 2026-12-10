//! Graphviz DOT text of a petritype net and its marking.
//!
//! One function, [`dot`], turns a net into the source of a `digraph`. Feed
//! the string to `dot -Tsvg`, or to any Graphviz binding, and you have the
//! picture: places as ovals holding their tokens, transitions as boxes, and
//! the kinds of input arc drawn apart, so that a reader can tell a token
//! being *taken* from one being *read*, and an arc that waits for a token
//! from one that an empty place satisfies.
//!
//! The renderer works over the net's read methods (its places, transitions,
//! arcs, groups, tokens and labels) and nothing else, so it draws a live
//! [`Net`] or an owned [`Snapshot`] alike ([`DotSource`] is the one trait
//! the two share here). That is the point of the snapshot: a
//! render thread owns a consistent copy of the state while the driver keeps
//! `&mut Net`, and the two renders are the same text:
//! `dot(&net) == dot(&net.snapshot()?)`.
//!
//! Nothing here is `&mut`, nothing drains events, and the output is a pure
//! function of the source and the [`Style`]: the same net and style always
//! give byte-identical text, which is what makes a diagram diffable and this
//! crate testable.
//!
//! # What it draws
//!
//! The shapes and colours mirror the Python petritype renderer, so a net
//! ported from Python looks like the Python one. What the Python renderer does not draw is marked
//! *new* below.
//!
//! | element | drawn as |
//! |---|---|
//! | place | `shape=oval, style=filled, fillcolor=deepskyblue, color=black, penwidth=1`; the label is the place name, then one line per token |
//! | transition | `shape=box, style=filled, fillcolor=lightgreen, color=black, penwidth=1`; straight under its name `×3`, its [auto-concurrency](petritype::TransitionBuilder::auto_concurrency), when it is above 1; then `10 per thread`, how many of its bodies [share a thread](petritype::TransitionBuilder::per_thread), when it is not 1; then its [priority](petritype::priority) in words, `priority 5` for a number other than 0 and `priority urgency` for a function named `urgency`; then its [guard](petritype::Guard) as one bracketed line, as coloured Petri nets draw one, never cut short: `[parcel.zone = van.zone and fits]`, a `same_key` as `arc.key = arc.key`, a designer's guard by its name, `all_of` joined by `and` with an inner one in round brackets; then `reads external state` for a transition that [declares](petritype::TransitionBuilder::reads_external_state) one of its functions reads what the net does not hold, with `: the clock` when it says what and `, rechecked every 1s` when it says how often, in seconds; a last line `<paused>` or `<lower, upper>` names the net [parameters](petritype::Param) its body is handed, in the body's order, so square brackets mean its guard alone. A `tooltip` has a line for each row the box has, in its order, starting with what the row shows: `Cook: the transition's name`, `×3: auto-concurrency, up to 3 firings in flight at once`, `10 per thread: 10 of its bodies share one of the run's threads`, `priority 5: holds back transitions of lower priority in this net`, `[open]: guard, which must pass for the transition to be enabled`, `reads external state: the clock: its guard, a filter or its priority reads what the net does not hold, so the net asks again rather than keeping the answer`, `<rush>: parameters the body reads` |
//! | transition, in flight | `fillcolor=gold, color=darkorange, penwidth=2` (this one is *working*) |
//! | transition, switched off | `fillcolor=lightgray, style="filled,dashed"` (*new*: the Python renderer had no switched-off state) |
//! | highlighted node | `color=magenta` (`color=red` for a failure), `penwidth=2` on a place and `3` on a transition; an in-flight transition keeps its gold, as in Python |
//! | input arc, the head at the transition: what it does | an arc that takes or reads keeps Graphviz's arrowhead; an [`InhibitorArc`](petritype::InhibitorArc), the literature's small circle, `arrowhead=odot`; an arc of a kind this version does not know, `arrowhead=none, headlabel="?"` |
//! | input arc, the line: whether tokens stay, and whether there is a filter | `color=black` for an arc that takes; `style=dotted, color=dimgray` for one whose tokens stay, a read and an inhibitor arc; `style=dashed` for an arc with a [filter](petritype::TakeArc::filter), in the same colours (Graphviz has no line of dashes and dots by turns, so a read with a filter is dashed in the read's grey); `penwidth=1` |
//! | input arc, the tail at the place: how many | nothing for one token; `taillabel="<n>"` for a [weight](petritype::TakeArc::count) above 1, or an inhibitor arc's count above 1; `dir=both, arrowtail=obox`, a hollow square, for a [`ResetArc`](petritype::ResetArc) or a [`SurveyArc`](petritype::SurveyArc) with no least; `dir=both, arrowtail=box`, a filled square, for one with a least, and a least above 1 as `taillabel="<n>"` beside the square, since Graphviz cannot write inside it |
//! | an input arc that names the ports it [reaches](petritype::TakeArc::reaching) | the head `arrowhead=normaldiamond`: a small diamond on the line behind the arrowhead, where Graphviz can put one; the ports are named in an inspector, not on the arc |
//! | output arc | `color=black, penwidth=1`, with no label: its name is the inspector's to show |
//! | highlighted arc | both its ends highlighted: the kind's shape is kept and its `color` and `penwidth` become `magenta`/`red` and `2` |
//! | [subnet place](petritype::NetBuilder::subnet_place) | `shape=Mrecord, style=filled, fillcolor=lightskyblue, color=black, penwidth=1`: one box with rounded corners, its label a record with the place's name as the title and a cell per port, in the subnet's order, showing the port's name and count; the cells are named `port0`, `port1`, ... by position, and the ports are not drawn as nodes of their own |
//! | highlighted subnet place | when the firing touched one of its ports, `color=magenta` (`red` for a failure) and `penwidth=2`, as a place |
//! | arc on a port, from outside | as its kind draws it, ending at the port's cell: `tailport=port<k>` for an input arc, `headport=port<k>` for an output arc |
//! | port place, in the drawing of the net that marks it (a subnet, a net a token carries, or the net drawn) | as a place, with `style="filled,dotted"`: one dotted ring, the border where tokens come in from outside (since 0.4.0, as the Python renderer since 2026-11-28; until then a second ring, `peripheries=2`) |
//! | place of a net [declared exposed](petritype::NetBuilder::exposed), whichever net is drawn | as a place, with `style="filled,dashed"`: a dashed outline, the place still filled, for a net that takes tokens from outside at every place (since 0.4.0, as the Python renderer since 2026-11-28). A port of an exposed net is dotted, as a port is anywhere, and never dashed as well. A subnet place's box is drawn as before; the subnet's own drawing shows whether the subnet is exposed |
//! | the net, settling a conflict its own way | one caption line under the drawing, the graph's `label` with `labelloc=b`, written last: `selector: prefer_reject` for a net with a [selector](petritype::NetBuilder::selector), whose tie-break is then not used, else `ties: last declared` or `ties: round robin` for its [tie-break](petritype::TieBreak); nothing for first declared with no selector (since 2026-12-07) |
//! | [group](petritype::NetBuilder::group) | a Graphviz cluster, `subgraph cluster_<n>` with `n` its position in declared order, `label` the group's name and `style=dotted`: a dotted frame round the group's places, a subnet place with its box, and then its transitions. The clusters follow the nodes in no group, in declared order. The frame is dotted since 0.4.0, as in the Python renderer, where it was dashed, so that it is not taken for an exposed net's places at a glance: of Graphviz's two patterns an exposed net's places take the longer dashes, and a frame and a port the dots |
//!
//! The marks of a way in are kept light: a port is one dotted ring, an exposed
//! net's place a dashed one, a group a dotted frame. With little visual
//! noise, a firing being outlined and tokens moving stay what catches the
//! eye. And only a nested net looks nested: a port's second ring, as it was
//! drawn until 0.4.0, read as a place inside a place. Highlighting composes
//! with each mark, changing only `color` and `penwidth`.
//!
//! The nodes in no group come first, at the top level, so a net with no
//! groups draws to the text it drew before groups existed. The node ids
//! stay `p<i>` and `t<i>` by position, whichever frame a node is drawn in.
//!
//! The Python renderer titles a subnet place's box with the template that
//! built its subnet as well, as it labels a place with its type. This one
//! labels a place with its name and its tokens, and titles the box with the
//! place's name, which a [`Snapshot`] gives as well as a [`Net`], so the two
//! still draw the same text. With [`Style::show_tokens`] off, a port's cell
//! shows its name alone.
//!
//! A token is drawn as its [`label`](petritype::Net::label), its `Debug`
//! truncated by the net's own limit, and never as its
//! [`TokenId`]: a diagram reads values, not ids. Long
//! places are cut off after [`Style::max_tokens`] lines with one `… and N
//! more`.
//!
//! # How an arc and a guard are drawn
//!
//! One rule for every drawing of a net, the viewer's and the Python
//! renderer's included. No words are written on an arc, and at most one
//! number. Each part of an input arc says one thing: the head what the arc
//! does, the line whether its tokens stay and whether it has a filter, and
//! the tail how many. A bare number is exact and a number with a square is
//! a least, and a number is always in the full colour, so it can be read
//! on a faint line. An inhibitor arc takes nothing, so its line is a read's: one rule
//! for every line, over the literature's solid line. What a filter is, and
//! which ports an arc reaches, an inspector says. Not taken: words beside
//! the arc; and the literature's double arrowhead for a reset arc, which
//! says nothing for an arc that reads all, and puts "how many" on the end
//! that says what the arc does.
//!
//! A guard is one bracketed line under its transition's name, as coloured
//! Petri nets draw one, never cut short; a designer's guard is shown by its
//! name, which is why it has one. Square brackets mean the guard alone, so
//! the parameters a body is handed are named in angle brackets: a name says
//! more than a type, such as a whole number, which was once written there.
//!
//! # Drawing a net
//!
//! ```
//! use petritype::{Lent, NetBuilder, TakeArc};
//!
//! let mut b = NetBuilder::new();
//! let inbox = b.place::<u32>("Inbox");
//! let out = b.place::<u32>("Out");
//! b.seed(inbox, [21]);
//! b.transition("Double", (TakeArc::new(inbox).named("inbox"),), (out.named("out"),), |n: Lent<u32>| (*n * 2,));
//! let net = b.build()?;
//!
//! let text = petritype_dot::dot(&net);
//! assert!(text.starts_with("digraph \"petritype\" {"));
//! assert!(text.contains("shape=oval"));
//! assert!(text.contains(r#"label="Inbox\n21""#), "the place and its one token");
//! assert!(text.contains("p0 -> t0 [color=black, penwidth=1];"));
//!
//! // The same text off an owned copy of the state, for a render thread.
//! assert_eq!(text, petritype_dot::dot(&net.snapshot()?));
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! # Showing what just happened
//!
//! The event log says what changed; [`Highlight::from_event`] turns one
//! event into the outline for the next frame, which is how an animation
//! shows a firing rather than only its result.
//!
//! ```
//! use petritype::{Launch, Lent, NetBuilder, TakeArc};
//! use petritype_dot::{Highlight, Style, dot_with};
//!
//! # let mut b = NetBuilder::new();
//! # let inbox = b.place::<u32>("Inbox");
//! # let out = b.place::<u32>("Out");
//! # b.seed(inbox, [21]);
//! # b.transition("Double", (TakeArc::new(inbox).named("inbox"),), (out.named("out"),), |n: Lent<u32>| (*n * 2,));
//! let mut net = b.build()?;
//! net.record_events(true);
//! net.step_with(Launch::WAIT)?;
//!
//! let last = net.drain_events().next_back().expect("the firing was logged");
//! let style = Style {
//!     highlight: Highlight::from_event(&last),
//!     ..Style::default()
//! };
//!
//! let text = dot_with(&net, &style);
//! assert!(text.contains("color=magenta, penwidth=3"), "the transition that fired");
//! assert!(text.contains("color=magenta, penwidth=2"), "the places it touched");
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

#![warn(missing_docs, missing_debug_implementations, unreachable_pub)]
#![forbid(unsafe_code)]

use std::collections::HashMap;
use std::fmt::{self, Write as _};
use std::time::Duration;

use petritype::{
    ArcInfo, ArcKind, Count, Does, Event, ExternalState, Filter, GuardInfo, Net, PlaceId,
    PlaceInfo, PriorityInfo, Snapshot, TieBreak, TokenId, TransitionId, TransitionInfo,
};

/// Anything the renderer can draw: a live [`Net`] or an owned [`Snapshot`].
///
/// The methods are the net's read methods, narrowed to what a diagram
/// needs, and they carry the names [`Net`] gives them. One deliberate
/// difference: [`token_ids`](DotSource::token_ids) yields ids alone, because
/// a diagram draws [`label`](DotSource::label)s rather than values, and the
/// erased `&dyn Any` of `Net::tokens` would only be thrown away.
///
/// Every method takes `&self`. A renderer never writes to the net, and never
/// drains its events.
///
/// A source of one's own should agree with itself, as [`Net`] and
/// [`Snapshot`] do: each arc names a place that
/// [`places`](DotSource::places) lists and a transition that
/// [`transitions`](DotSource::transitions) lists, each port's `port_of` a
/// subnet place it lists, each node's `group` one that
/// [`groups`](DotSource::groups) lists, and [`label`](DotSource::label)
/// renders each token [`token_ids`](DotSource::token_ids) yields. A source
/// that disagrees with itself is drawn as far as it agrees, in these ways
/// (since 2026-11-28; until then the renderer panicked on an arc whose
/// ends the source did not list, and left out a node whose group it did not
/// list):
///
/// - an arc on a place or a transition the source does not list, or on a
///   port whose subnet place it does not list, is left undrawn;
/// - a node whose group the source does not list is drawn among the nodes
///   in no group;
/// - a token whose label is `None` is drawn as an empty line.
pub trait DotSource {
    /// Every place, in id order, with its name, token type and count:
    /// [`Net::places`].
    fn places(&self) -> impl Iterator<Item = (PlaceId, PlaceInfo<'_>)>;

    /// Every transition, in declaration order, with its inputs, parameter
    /// type names, outputs and switches: [`Net::transitions`].
    fn transitions(&self) -> impl Iterator<Item = (TransitionId, TransitionInfo<'_>)>;

    /// Every arc, one at a time, in [`Net::arcs`] order: each transition in
    /// id order, its input arcs and then its output arcs.
    fn arcs(&self) -> impl Iterator<Item = ArcInfo>;

    /// The names of the net's groups, in declared order: [`Net::groups`].
    /// Each is drawn as a cluster of the places and transitions whose
    /// `group` it names.
    fn groups(&self) -> impl Iterator<Item = &str>;

    /// Whether the net's definition declared it exposed: [`Net::is_exposed`].
    /// Every place of an exposed net but a port and a subnet place is drawn
    /// with a dashed outline (since 0.4.0). The default is false, as a net
    /// is encapsulated unless its definition says otherwise, so a source of one's
    /// own that draws an exposed net says so.
    fn is_exposed(&self) -> bool {
        false
    }

    /// How the net breaks ties: [`Net::tie_break`] (since 2026-12-07). A
    /// net that departs from the default, first declared, says so in a
    /// caption under it. The default is first declared, so a source of
    /// one's own that draws another says so.
    fn tie_break(&self) -> TieBreak {
        TieBreak::FirstDeclared
    }

    /// The name of the net's selector, `None` for a net without one:
    /// [`Net::selector_name`] (since 2026-12-07). A net with one says so in
    /// a caption under it, in place of its tie-break, which it does not
    /// use. The default is none.
    fn selector_name(&self) -> Option<&str> {
        None
    }

    /// The ids of a place's tokens, oldest first: [`Net::tokens`] without the
    /// values.
    fn token_ids(&self, place: PlaceId) -> impl Iterator<Item = TokenId>;

    /// One token rendered with its type's `Debug`, already truncated:
    /// [`Net::label`].
    fn label(&self, place: PlaceId, token: TokenId) -> Option<String>;
}

impl DotSource for Net {
    fn places(&self) -> impl Iterator<Item = (PlaceId, PlaceInfo<'_>)> {
        Net::places(self)
    }

    fn transitions(&self) -> impl Iterator<Item = (TransitionId, TransitionInfo<'_>)> {
        Net::transitions(self)
    }

    fn arcs(&self) -> impl Iterator<Item = ArcInfo> {
        Net::arcs(self)
    }

    fn groups(&self) -> impl Iterator<Item = &str> {
        Net::groups(self)
    }

    fn is_exposed(&self) -> bool {
        Net::is_exposed(self)
    }

    fn tie_break(&self) -> TieBreak {
        Net::tie_break(self)
    }

    fn selector_name(&self) -> Option<&str> {
        Net::selector_name(self)
    }

    fn token_ids(&self, place: PlaceId) -> impl Iterator<Item = TokenId> {
        Net::tokens(self, place).map(|(id, _)| id)
    }

    fn label(&self, place: PlaceId, token: TokenId) -> Option<String> {
        Net::label(self, place, token)
    }
}

impl DotSource for Snapshot {
    fn places(&self) -> impl Iterator<Item = (PlaceId, PlaceInfo<'_>)> {
        Snapshot::places(self)
    }

    fn transitions(&self) -> impl Iterator<Item = (TransitionId, TransitionInfo<'_>)> {
        Snapshot::transitions(self)
    }

    fn arcs(&self) -> impl Iterator<Item = ArcInfo> {
        Snapshot::arcs(self)
    }

    fn groups(&self) -> impl Iterator<Item = &str> {
        Snapshot::groups(self)
    }

    fn is_exposed(&self) -> bool {
        Snapshot::is_exposed(self)
    }

    fn tie_break(&self) -> TieBreak {
        Snapshot::tie_break(self)
    }

    fn selector_name(&self) -> Option<&str> {
        Snapshot::selector_name(self)
    }

    fn token_ids(&self, place: PlaceId) -> impl Iterator<Item = TokenId> {
        Snapshot::tokens(self, place).map(|(id, _)| id)
    }

    fn label(&self, place: PlaceId, token: TokenId) -> Option<String> {
        Snapshot::label(self, place, token)
    }
}

/// Which way Graphviz lays the graph out.
///
/// [`TB`](RankDir::TB) is Graphviz's own default, and what the Python
/// renderer drew with; [`LR`](RankDir::LR) suits a long pipeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RankDir {
    /// Top to bottom.
    #[default]
    TB,
    /// Left to right.
    LR,
}

impl RankDir {
    /// The `rankdir=` value, as Graphviz spells it.
    fn as_str(self) -> &'static str {
        match self {
            RankDir::TB => "TB",
            RankDir::LR => "LR",
        }
    }
}

/// What to outline as "this just happened", derived from one [`Event`] by
/// [`from_event`](Highlight::from_event).
///
/// One transition and the places that firing touched. A renderer holds the
/// highlight for one frame: the event log is the cheap update channel, and
/// this is what a frame makes of the last entry in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Highlight {
    /// The transition the event was about.
    pub transition: TransitionId,
    /// The places its tokens were taken or read from, or placed into, each
    /// named once.
    pub places: Vec<PlaceId>,
    /// Whether the event was an [`Event::Failed`], which is drawn red rather
    /// than magenta.
    pub failed: bool,
}

impl Highlight {
    /// The highlight one event asks for, or `None` for an event that is not
    /// about a firing.
    ///
    /// - [`Launched`](Event::Launched): the transition and the places it
    ///   took or read from. The firing is in flight, and the transition will
    ///   also draw itself gold.
    /// - [`Landed`](Event::Landed): the transition and the places
    ///   it produced into. What it took was reported by the
    ///   [`Launched`](Event::Launched) that opened the firing, which is not
    ///   this event.
    /// - [`Failed`](Event::Failed): the transition and the places it put
    ///   tokens back into, with [`failed`](Highlight::failed) set.
    /// - Everything else ([`Added`](Event::Added), [`Removed`](Event::Removed),
    ///   [`Mutated`](Event::Mutated), [`Switched`](Event::Switched),
    ///   [`ParamChanged`](Event::ParamChanged)) names no firing, so there is
    ///   nothing to outline: `None`.
    ///
    /// ```
    /// # use petritype::{Event, Launch, Lent, NetBuilder, TakeArc};
    /// # use petritype_dot::Highlight;
    /// # let mut b = NetBuilder::new();
    /// # let inbox = b.place::<u32>("Inbox");
    /// # let out = b.place::<u32>("Out");
    /// # b.seed(inbox, [1]);
    /// # let double = b
    /// #     .transition("Double", (TakeArc::new(inbox).named("inbox"),), (out.named("out"),), |n: Lent<u32>| (*n * 2,))
    /// #     .id();
    /// # let mut net = b.build()?;
    /// net.record_events(true);
    /// net.step_with(Launch::WAIT)?;
    /// let events: Vec<Event> = net.drain_events().collect();
    /// let [launched, landed] = &events[..] else { panic!("a firing logs two events") };
    /// let highlight = Highlight::from_event(launched).expect("a firing is highlightable");
    /// assert_eq!(highlight.transition, double);
    /// assert_eq!(highlight.places, [inbox.id()]);
    /// assert!(!highlight.failed);
    /// let highlight = Highlight::from_event(landed).expect("a firing is highlightable");
    /// assert_eq!(highlight.places, [out.id()]);
    ///
    /// // A parameter change is not a firing.
    /// assert_eq!(Highlight::from_event(&Event::ParamChanged { name: "cfg".into() }), None);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn from_event(event: &Event) -> Option<Highlight> {
        let (transition, touched, failed): (_, Vec<PlaceId>, _) = match event {
            Event::Launched {
                transition, tokens, ..
            } => (*transition, tokens.iter().map(|t| t.place).collect(), false),
            Event::Landed {
                transition,
                produced,
                ..
            } => (
                *transition,
                produced.iter().map(|t| t.place).collect(),
                false,
            ),
            Event::Failed {
                transition,
                put_back,
                ..
            } => (
                *transition,
                put_back.iter().map(|t| t.place).collect(),
                true,
            ),
            _ => return None,
        };
        let mut places: Vec<PlaceId> = Vec::new();
        for place in touched {
            if !places.contains(&place) {
                places.push(place);
            }
        }
        Some(Highlight {
            transition,
            places,
            failed,
        })
    }

    /// The outline colour this highlight draws with.
    fn colour(&self) -> &'static str {
        if self.failed { "red" } else { "magenta" }
    }
}

/// How to draw: layout, how much of the marking to show, and what to outline.
///
/// An ordinary exhaustive struct with a [`Default`], like
/// [`drivers::Limits`](petritype::drivers::Limits), so one field is changed
/// by naming it and taking the rest. Two styles compare with `==` and `Eq`,
/// so a renderer can tell when the style it draws with changed:
///
/// ```
/// use petritype_dot::{RankDir, Style};
///
/// let wide = Style {
///     rankdir: RankDir::LR,
///     ..Style::default()
/// };
/// assert_eq!(wide.max_tokens, 10);
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Style {
    /// Which way Graphviz lays the graph out. Default [`RankDir::TB`].
    pub rankdir: RankDir,
    /// Whether a place's label lists its tokens, one per line under the
    /// place's name, and a subnet place's cells count their ports' tokens.
    /// Default true; false draws the topology alone.
    pub show_tokens: bool,
    /// How many token lines a place shows before it gives up and writes
    /// `… and N more`. Default 10.
    pub max_tokens: usize,
    /// The firing to outline, usually [`Highlight::from_event`] of the last
    /// event. Default `None`: a resting diagram.
    pub highlight: Option<Highlight>,
    /// The name of the `digraph`. Default `"petritype"`.
    pub graph_name: String,
}

impl Default for Style {
    fn default() -> Self {
        Style {
            rankdir: RankDir::default(),
            show_tokens: true,
            max_tokens: 10,
            highlight: None,
            graph_name: String::from("petritype"),
        }
    }
}

impl Style {
    /// Whether this place is part of the highlighted firing.
    fn highlights_place(&self, place: PlaceId) -> bool {
        self.highlight
            .as_ref()
            .is_some_and(|highlight| highlight.places.contains(&place))
    }

    /// Whether this is the highlighted transition.
    fn highlights_transition(&self, transition: TransitionId) -> bool {
        self.highlight
            .as_ref()
            .is_some_and(|highlight| highlight.transition == transition)
    }

    /// The outline colour, or `"magenta"` when nothing is highlighted and the
    /// answer is never asked for.
    fn colour(&self) -> &'static str {
        self.highlight.as_ref().map_or("magenta", Highlight::colour)
    }
}

/// The DOT source of a net or a snapshot, with [`Style::default`].
///
/// See the [crate docs](self) for what it draws; [`dot_with`] is the same
/// with the style in hand.
pub fn dot(source: &impl DotSource) -> String {
    dot_with(source, &Style::default())
}

/// The DOT source of a net or a snapshot, drawn the given way.
///
/// ```
/// # use petritype::{Lent, NetBuilder, TakeArc};
/// # use petritype_dot::{RankDir, Style, dot_with};
/// # let mut b = NetBuilder::new();
/// # let inbox = b.place::<u32>("Inbox");
/// # let out = b.place::<u32>("Out");
/// # b.seed(inbox, [1, 2, 3]);
/// # b.transition("Double", (TakeArc::new(inbox).named("inbox"),), (out.named("out"),), |n: Lent<u32>| (*n * 2,));
/// # let net = b.build()?;
/// let topology_only = Style {
///     rankdir: RankDir::LR,
///     show_tokens: false,
///     graph_name: String::from("pipeline"),
///     ..Style::default()
/// };
/// let text = dot_with(&net, &topology_only);
/// assert!(text.starts_with("digraph \"pipeline\" {\n  rankdir=LR;"));
/// assert!(text.contains(r#"label="Inbox""#), "the name, and no tokens under it");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn dot_with(source: &impl DotSource, style: &Style) -> String {
    let mut out = String::new();
    render(source, style, &mut out).expect("writing into a String cannot fail");
    out
}

/// The whole graph. Split out so that the one `expect` above covers every
/// `write!` in the crate: a `String` is an infallible `fmt::Write`.
fn render(source: &impl DotSource, style: &Style, out: &mut String) -> fmt::Result {
    let places: HashMap<PlaceId, usize> = source
        .places()
        .enumerate()
        .map(|(index, (id, _))| (id, index))
        .collect();
    // The cell of each port of a subnet place, by the place the outer net has
    // for the port: the subnet place, and the port's position among its
    // ports, which names the cell (`port0`, `port1`, ...), so no character of
    // a port's name reaches the drawing's syntax.
    let mut cells: HashMap<PlaceId, (PlaceId, usize)> = HashMap::new();
    let mut ports_of: HashMap<PlaceId, usize> = HashMap::new();
    for (id, info) in source.places() {
        if let Some(subnet) = info.port_of {
            let position = ports_of.entry(subnet).or_default();
            cells.insert(id, (subnet, *position));
            *position += 1;
        }
    }
    // Where an arc on a place ends: its node, and the cell for a port.
    // `None` for a place the source does not list, or a port whose subnet
    // place it does not: a source whose ids disagree has that arc left
    // undrawn, rather than the drawing refused.
    let end = |place: PlaceId| match cells.get(&place) {
        Some(&(subnet, position)) => places.get(&subnet).map(|&node| (node, Some(position))),
        None => places.get(&place).map(|&node| (node, None)),
    };
    let transitions: HashMap<TransitionId, usize> = source
        .transitions()
        .enumerate()
        .map(|(index, (id, _))| (id, index))
        .collect();

    writeln!(out, "digraph \"{}\" {{", escape(&style.graph_name))?;
    writeln!(out, "  rankdir={};", style.rankdir.as_str())?;
    writeln!(out, "  node [fontname=\"Helvetica\"];")?;

    // The nodes in no group, at the top level: every node of a net with no
    // groups, in the order it always had. A node whose group the source
    // does not list is drawn here too, so that it is drawn at all.
    let groups: Vec<&str> = source.groups().collect();
    let loose = |group: Option<&str>| group.is_none_or(|name| !groups.contains(&name));
    for (index, (id, info)) in source.places().enumerate() {
        // A port of a subnet place is drawn as a cell of that place's box.
        if info.port_of.is_none() && loose(info.group) {
            writeln!(out, "  {}", place_node(source, style, index, id, info))?;
        }
    }
    for (index, (id, info)) in source.transitions().enumerate() {
        if loose(info.group) {
            writeln!(out, "  {}", transition_node(style, index, id, info))?;
        }
    }
    // Each group, in declared order, as a cluster holding its places and
    // then its transitions, so that Graphviz draws a dotted frame round
    // them with the group's name as its title, its dots told apart from
    // the longer dashes of an exposed net's places. A subnet place in a group
    // is drawn inside it, its ports in its box.
    for (position, &name) in groups.iter().enumerate() {
        writeln!(out, "  subgraph cluster_{position} {{")?;
        writeln!(out, "    label=\"{}\";", escape(name))?;
        writeln!(out, "    style=dotted;")?;
        for (index, (id, info)) in source.places().enumerate() {
            if info.port_of.is_none() && info.group == Some(name) {
                writeln!(out, "    {}", place_node(source, style, index, id, info))?;
            }
        }
        for (index, (id, info)) in source.transitions().enumerate() {
            if info.group == Some(name) {
                writeln!(out, "    {}", transition_node(style, index, id, info))?;
            }
        }
        writeln!(out, "  }}")?;
    }

    for arc in source.arcs() {
        let drawn = match arc {
            ArcInfo::Input {
                place,
                transition,
                kind,
                filter,
                reaches,
                ..
            } => {
                let lit = style.highlights_place(place) && style.highlights_transition(transition);
                let (Some((node, cell)), Some(to)) = (end(place), transitions.get(&transition))
                else {
                    continue;
                };
                let mut attrs =
                    input_attrs(kind, filter.as_ref(), &reaches, lit.then(|| style.colour()));
                if let Some(cell) = cell {
                    attrs.push_str(&format!(", tailport=port{cell}"));
                }
                Some((format!("p{node}"), format!("t{to}"), attrs))
            }
            ArcInfo::Output {
                transition, place, ..
            } => {
                let lit = style.highlights_place(place) && style.highlights_transition(transition);
                let (Some((node, cell)), Some(from)) = (end(place), transitions.get(&transition))
                else {
                    continue;
                };
                let mut attrs = output_attrs(lit.then(|| style.colour()));
                if let Some(cell) = cell {
                    attrs.push_str(&format!(", headport=port{cell}"));
                }
                Some((format!("t{from}"), format!("p{node}"), attrs))
            }
            // `ArcInfo` is `#[non_exhaustive]`: a kind of arc this renderer
            // has never heard of is left undrawn rather than guessed at.
            _ => None,
        };
        let Some((from, to, attrs)) = drawn else {
            continue;
        };
        writeln!(out, "  {from} -> {to} [{attrs}];")?;
    }

    // How the net settles a conflict, under it, where it departs from the
    // default. Written last, so that no group's frame takes it for its own.
    if let Some(caption) = caption(source.tie_break(), source.selector_name()) {
        writeln!(out, "  label=\"{}\";", escape(&caption))?;
        writeln!(out, "  labelloc=b;")?;
    }

    writeln!(out, "}}")
}

/// The caption under a net, one line, only where it departs from the
/// default: `selector: <name>` for a net with a selector, whose tie-break
/// is then not used; `ties: last declared` or `ties: round robin`; and
/// nothing for first declared with no selector. The Python renderer words
/// it alike.
fn caption(tie_break: TieBreak, selector: Option<&str>) -> Option<String> {
    if let Some(selector) = selector {
        return Some(format!("selector: {selector}"));
    }
    match tie_break {
        TieBreak::LastDeclared => Some("ties: last declared".to_owned()),
        TieBreak::RoundRobin => Some("ties: round robin".to_owned()),
        _ => None,
    }
}

/// One place's node statement, `p<index> [...];`: an oval with its name and
/// tokens, or a subnet place's box with a cell per port.
fn place_node(
    source: &impl DotSource,
    style: &Style,
    index: usize,
    id: PlaceId,
    info: PlaceInfo<'_>,
) -> String {
    if info.subnet {
        let ports: Vec<(PlaceId, PlaceInfo<'_>)> = source
            .places()
            .filter(|(_, port)| port.port_of == Some(id))
            .collect();
        // Outlined when the firing touched one of its ports.
        let (colour, penwidth) = if ports.iter().any(|(port, _)| style.highlights_place(*port)) {
            (style.colour(), 2)
        } else {
            ("black", 1)
        };
        return format!(
            "p{index} [shape=Mrecord, style=filled, fillcolor=lightskyblue, \
             color={colour}, penwidth={penwidth}, label=\"{}\"];",
            subnet_label(style, info.name, &ports),
        );
    }
    let (colour, penwidth) = if style.highlights_place(id) {
        (style.colour(), 2)
    } else {
        ("black", 1)
    };
    // A port in the drawing of the net that marks it: one dotted ring, the
    // border where tokens come in (a second ring looked like a place inside
    // a place). A place of an exposed net, which takes tokens from outside
    // anywhere: dashed, filled still. A port of an exposed net keeps its dots
    // alone, so the two marks never combine.
    let node_style = if info.port {
        "\"filled,dotted\""
    } else if source.is_exposed() {
        "\"filled,dashed\""
    } else {
        "filled"
    };
    format!(
        "p{index} [shape=oval, style={node_style}, fillcolor=deepskyblue, \
         color={colour}, penwidth={penwidth}, label=\"{}\"];",
        escape(&place_label(source, style, id, info.name)),
    )
}

/// One transition's node statement, `t<index> [...];`: a box, coloured by
/// its switch, the highlight and whether it is in flight.
fn transition_node(
    style: &Style,
    index: usize,
    id: TransitionId,
    info: TransitionInfo<'_>,
) -> String {
    let mut fillcolor = "lightgreen";
    let mut node_style = "filled";
    let mut colour = "black";
    let mut penwidth = 1;
    if !info.switched_on {
        fillcolor = "lightgray";
        node_style = "\"filled,dashed\"";
    }
    if style.highlights_transition(id) {
        colour = style.colour();
        penwidth = 3;
    }
    // In flight wins over the outline, as in the Python renderer: what a
    // transition is doing right now beats what it did a moment ago.
    if info.in_flight {
        fillcolor = "gold";
        colour = "darkorange";
        penwidth = 2;
    }
    let rows = transition_rows(
        info.name,
        info.auto_concurrency,
        info.per_thread,
        info.priority,
        info.guard,
        info.reads_external_state,
        info.param_names,
    );
    format!(
        "t{index} [shape=box, style={node_style}, fillcolor={fillcolor}, \
         color={colour}, penwidth={penwidth}, label=\"{}\", tooltip=\"{}\"];",
        escape(&transition_label(&rows)),
        escape(&transition_tooltip(&rows)),
    )
}

/// A place's label: its name, then one line per token while there is room.
/// The tokens are read once, in one pass: the first ones labelled and the
/// rest only counted, with no list of every token made on the way.
fn place_label(source: &impl DotSource, style: &Style, place: PlaceId, name: &str) -> String {
    let mut label = String::from(name);
    if !style.show_tokens {
        return label;
    }
    let mut tokens = source.token_ids(place);
    for token in tokens.by_ref().take(style.max_tokens) {
        label.push('\n');
        label.push_str(&source.label(place, token).unwrap_or_default());
    }
    let more = tokens.count();
    if more > 0 {
        label.push('\n');
        label.push_str(&format!("… and {more} more"));
    }
    label
}

/// A closed subnet place's label, for `shape=Mrecord` (a box with rounded
/// corners): the place's name as the title, then one cell per port, in the
/// subnet's order, with the port's name and, unless the style hides tokens,
/// its count. The cells are named `port0`, `port1`, ... by position, and an
/// arc on a port ends at its cell through that name. Every field is escaped
/// for a record ([`record_text`]), so the result goes between the quotes as
/// it is.
fn subnet_label(style: &Style, name: &str, ports: &[(PlaceId, PlaceInfo<'_>)]) -> String {
    let cells: Vec<String> = ports
        .iter()
        .enumerate()
        .map(|(position, (_, port))| {
            let text = if style.show_tokens {
                format!("{}\n{}", port.name, port.count)
            } else {
                port.name.to_owned()
            };
            format!("<port{position}> {}", record_text(&text))
        })
        .collect();
    if cells.is_empty() {
        format!("{{{}}}", record_text(name))
    } else {
        format!("{{{}|{{{}}}}}", record_text(name), cells.join("|"))
    }
}

/// Text for one field of a Graphviz record label, inside a DOT double-quoted
/// string: each character a record or the quotes give a meaning
/// (`\ { } | < > "`) escaped with a backslash, and each line break written
/// as `\n`, so a name is drawn as it is, whatever characters it holds, once
/// [`drawable`]. The Python renderer escapes a record the same way.
fn record_text(text: &str) -> String {
    let text = drawable(text);
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '\\' | '{' | '}' | '|' | '<' | '>' | '"' => {
                out.push('\\');
                out.push(ch);
            }
            '\n' => out.push_str("\\n"),
            _ => out.push(ch),
        }
    }
    out
}

/// The rows of a transition's box, each with what it is in words, so that
/// its label and its tooltip are built from one list and cannot disagree:
/// its name; its auto-concurrency, `×3`, when it is above 1, as an arc's
/// weight is drawn only above 1; how many of its bodies share a thread,
/// `10 per thread`, when it is not 1; its priority in words, `priority 5` for a
/// number other than 0, the default, which draws nothing, and `priority
/// urgency` for a function named `urgency`; its guard in square brackets;
/// `reads external state` when it declares that one of its functions reads
/// what the net does not hold, with `: the clock` when it says what and
/// `, rechecked every 1s` when it says how often; and the names of the net
/// parameters its body is handed in angle brackets, so that square brackets
/// on a transition mean its guard alone. The Python renderer words the rows
/// it has alike (`NodeLabel.transition_rows`).
fn transition_rows(
    name: &str,
    auto_concurrency: u32,
    per_thread: u32,
    priority: &PriorityInfo,
    guard: Option<&GuardInfo>,
    external: Option<&ExternalState>,
    params: &[String],
) -> Vec<(String, String)> {
    let mut rows = vec![(name.to_owned(), "the transition's name".to_owned())];
    if auto_concurrency > 1 {
        rows.push((
            format!("×{auto_concurrency}"),
            format!("auto-concurrency, up to {auto_concurrency} firings in flight at once"),
        ));
    }
    if per_thread != 1 {
        rows.push((
            format!("{per_thread} per thread"),
            format!("{per_thread} of its bodies share one of the run's threads"),
        ));
    }
    let drawn = match (priority.function(), priority.number()) {
        (Some(function), _) => Some(function.name().to_owned()),
        (None, Some(number)) if number != 0.0 => Some(number.to_string()),
        _ => None,
    };
    if let Some(drawn) = drawn {
        rows.push((
            format!("priority {drawn}"),
            "holds back transitions of lower priority in this net".to_owned(),
        ));
    }
    if let Some(guard) = guard {
        rows.push((
            format!("[{}]", guard_label(guard)),
            "guard, which must pass for the transition to be enabled".to_owned(),
        ));
    }
    if let Some(external) = external {
        let mut row = String::from("reads external state");
        if let Some(what) = &external.what {
            row.push_str(": ");
            row.push_str(what);
        }
        if let Some(interval) = external.recheck_every {
            row.push_str(", rechecked every ");
            row.push_str(&seconds(interval));
        }
        rows.push((
            row,
            "its guard, a filter or its priority reads what the net does not hold, \
             so the net asks again rather than keeping the answer"
                .to_owned(),
        ));
    }
    if !params.is_empty() {
        rows.push((
            format!("<{}>", params.join(", ")),
            "parameters the body reads".to_owned(),
        ));
    }
    rows
}

/// A duration in seconds, the unit the protocol writes it in, with no
/// trailing zeros: `1s`, `90s`, `0.5s`, `1.25s`.
fn seconds(duration: Duration) -> String {
    format!("{}s", duration.as_secs_f64())
}

/// A transition's label: its [rows](transition_rows), one to a line.
fn transition_label(rows: &[(String, String)]) -> String {
    rows.iter()
        .map(|(row, _)| row.as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

/// A transition's `tooltip`: a line for each of its
/// [rows](transition_rows), in the box's order, starting with what the row
/// shows and saying what it is, `×3: auto-concurrency, up to 3 firings in
/// flight at once`.
fn transition_tooltip(rows: &[(String, String)]) -> String {
    rows.iter()
        .map(|(row, what)| format!("{row}: {what}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The attributes of a place → transition arc, as the definition's
/// drawing has it: no words on the arc; the head says what it does, the
/// line whether its tokens stay and whether it has a filter, the tail how
/// many.
fn input_attrs(
    kind: ArcKind,
    filter: Option<&Filter>,
    reaches: &[String],
    highlight: Option<&str>,
) -> String {
    let stays = kind.does != Does::Take;
    let mut attrs: Vec<String> = Vec::new();
    // The line.
    if filter.is_some() {
        attrs.push(String::from("style=dashed"));
    } else if stays {
        attrs.push(String::from("style=dotted"));
    }
    attrs.push(String::from(if stays {
        "color=dimgray"
    } else {
        "color=black"
    }));
    // The head.
    match kind.does {
        Does::Take if reaches.is_empty() => {}
        Does::Take => attrs.push(String::from("arrowhead=normaldiamond")),
        Does::Read => attrs.push(String::from("arrowhead=normal")),
        Does::Inhibit => attrs.push(String::from("arrowhead=odot")),
        // `Does` is `#[non_exhaustive]`: what this renderer has never
        // heard of is drawn as unknown, never as an arc that takes.
        _ => {
            attrs.push(String::from("arrowhead=none"));
            attrs.push(String::from("headlabel=\"?\""));
        }
    }
    attrs.push(String::from("penwidth=1"));
    // The tail.
    match kind.count {
        Count::Number(count) if count > 1 => attrs.push(format!("taillabel=\"{count}\"")),
        Count::Number(_) => {}
        Count::All { at_least } => {
            attrs.push(String::from("dir=both"));
            attrs.push(String::from(if at_least == 0 {
                "arrowtail=obox"
            } else {
                "arrowtail=box"
            }));
            if at_least > 1 {
                attrs.push(format!("taillabel=\"{at_least}\""));
            }
        }
    }
    join_attrs(attrs, highlight)
}

/// A transition's guard as a reader writes one, never cut short:
/// `parcel.zone = van.zone` for a `same_key`, a designer's guard by its
/// name, and `all_of` as its guards joined by `and`, an inner one in
/// brackets. The label puts it in square
/// brackets under the transition's name, as coloured Petri nets draw a
/// guard.
fn guard_label(guard: &GuardInfo) -> String {
    match guard {
        GuardInfo::SameKey { arcs: [a, b] } => {
            format!("{}.{} = {}.{}", a.arc, a.key, b.arc, b.key)
        }
        GuardInfo::AllOf { guards } => guards
            .iter()
            .map(|guard| match guard {
                GuardInfo::AllOf { .. } => format!("({})", guard_label(guard)),
                _ => guard_label(guard),
            })
            .collect::<Vec<_>>()
            .join(" and "),
        GuardInfo::Function(function) => function.name().to_owned(),
        // `GuardInfo` is `#[non_exhaustive]`: a guard this version cannot
        // spell is still a guard.
        _ => String::from("?"),
    }
}

/// The attributes of a transition → place arc. It carries no words: which
/// output a body's result is given for is the arc's name, which an
/// inspector shows.
fn output_attrs(highlight: Option<&str>) -> String {
    join_attrs(
        vec![String::from("color=black"), String::from("penwidth=1")],
        highlight,
    )
}

/// Joins an arc's attributes, recolouring it if it is part of the
/// highlighted firing.
///
/// A highlight replaces `color` and `penwidth` and leaves everything else
/// alone, so an arc with a filter stays dashed and a read arc dotted: the
/// outline says *what happened*, the shape says *what kind of arc it is*,
/// and neither should hide the other.
fn join_attrs(attrs: Vec<String>, highlight: Option<&str>) -> String {
    let attrs: Vec<String> = match highlight {
        None => attrs,
        Some(colour) => attrs
            .into_iter()
            .map(|attr| {
                if attr.starts_with("color=") {
                    format!("color={colour}")
                } else if attr.starts_with("penwidth=") {
                    String::from("penwidth=2")
                } else {
                    attr
                }
            })
            .collect(),
    };
    attrs.join(", ")
}

/// A string as a DOT double-quoted label.
///
/// A token's label is whatever its `Debug` printed, so it may hold anything:
/// a quote, a backslash, a newline. Once [`drawable`], the first two are
/// escaped and the third becomes a `\n`, which Graphviz draws as a line
/// break. That is exactly what the multi-line labels this crate builds
/// want.
fn escape(text: &str) -> String {
    let text = drawable(text);
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            _ => out.push(ch),
        }
    }
    out
}

/// `text` with the characters Graphviz cannot draw as they are made
/// drawable (since 2026-11-28): a tab becomes four spaces, a carriage
/// return a line break, a carriage return and a line feed one line break,
/// and a NUL is left out. Graphviz draws a tab and a carriage return in ways
/// of its own, and a NUL in its input makes `dot` fail. Only the drawing
/// changes: a name stays as it is in the net and on the wire. The Python
/// renderer makes the same choices.
fn drawable(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\t' => out.push_str("    "),
            '\r' => {
                chars.next_if_eq(&'\n');
                out.push('\n');
            }
            '\0' => {}
            _ => out.push(ch),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{
        caption, drawable, escape, join_attrs, record_text, seconds, transition_label,
        transition_rows, transition_tooltip,
    };
    use petritype::{Priority, PriorityInfo, TieBreak};

    /// The label of a transition with no guard and the default priority.
    fn transition_label_of(name: &str, auto_concurrency: u32, params: &[String]) -> String {
        let priority = PriorityInfo::default();
        transition_label(&transition_rows(
            name,
            auto_concurrency,
            1,
            &priority,
            None,
            None,
            params,
        ))
    }

    /// The tooltip of a transition with no guard and the default priority.
    fn tooltip_of(name: &str, auto_concurrency: u32, params: &[String]) -> String {
        let priority = PriorityInfo::default();
        transition_tooltip(&transition_rows(
            name,
            auto_concurrency,
            1,
            &priority,
            None,
            None,
            params,
        ))
    }

    /// A priority other than the default 0 is a row in words after the
    /// auto-concurrency and before the guard and the parameters, a number
    /// as itself and a function by its name, its tooltip line saying what
    /// it does.
    #[test]
    fn a_priority_is_a_row_in_words_after_the_auto_concurrency() {
        let names = [String::from("rush")];
        let rows = |priority: Priority| {
            let rows = transition_rows("Cook", 2, 1, priority.info(), None, None, &names);
            (transition_label(&rows), transition_tooltip(&rows))
        };
        assert_eq!(rows(Priority::number(0.0)).0, "Cook\n×2\n<rush>");
        let (label, tooltip) = rows(Priority::number(5.0));
        assert_eq!(label, "Cook\n×2\npriority 5\n<rush>");
        assert!(
            tooltip
                .contains("\npriority 5: holds back transitions of lower priority in this net\n"),
            "{tooltip}"
        );
        assert_eq!(
            rows(Priority::number(-1.5)).0,
            "Cook\n×2\npriority -1.5\n<rush>"
        );
        let urgency = Priority::function("urgency", ("order",), |_: &u32| 1.0);
        let (label, tooltip) = rows(urgency);
        assert_eq!(label, "Cook\n×2\npriority urgency\n<rush>");
        assert!(
            tooltip.contains(
                "\npriority urgency: holds back transitions of lower priority in this net\n"
            ),
            "{tooltip}"
        );
        // Before the guard.
        let guard = petritype::Guard::function("open", ("order",), |_: &u32| true);
        let rows = transition_rows(
            "Cook",
            1,
            1,
            Priority::number(2.0).info(),
            Some(guard.info()),
            None,
            &[],
        );
        assert_eq!(transition_label(&rows), "Cook\npriority 2\n[open]");
    }

    /// How many bodies share a thread is a row when it is not 1, after the
    /// auto-concurrency and before the priority, its tooltip line saying
    /// what it means.
    #[test]
    fn per_thread_other_than_one_is_a_row_after_the_auto_concurrency() {
        let names = [String::from("rush")];
        let rows = |per_thread: u32| {
            let rows = transition_rows(
                "Fetch",
                20,
                per_thread,
                Priority::number(5.0).info(),
                None,
                None,
                &names,
            );
            (transition_label(&rows), transition_tooltip(&rows))
        };
        assert_eq!(rows(1).0, "Fetch\n×20\npriority 5\n<rush>");
        let (label, tooltip) = rows(10);
        assert_eq!(label, "Fetch\n×20\n10 per thread\npriority 5\n<rush>");
        assert_eq!(
            tooltip,
            "Fetch: the transition's name\n\
             ×20: auto-concurrency, up to 20 firings in flight at once\n\
             10 per thread: 10 of its bodies share one of the run's threads\n\
             priority 5: holds back transitions of lower priority in this net\n\
             <rush>: parameters the body reads"
        );
        let rows = transition_rows("Fetch", 1, 3, &PriorityInfo::default(), None, None, &[]);
        assert_eq!(transition_label(&rows), "Fetch\n3 per thread");
    }

    /// A transition that declares it reads external state has a row for it,
    /// after its guard and before its parameters: `reads external state`,
    /// with `: <what>` when it says what and `, rechecked every <seconds>`
    /// when it says how often, and a tooltip line saying what it means. One
    /// that declares none has no such row.
    #[test]
    fn reading_external_state_is_a_row_after_the_guard() {
        use petritype::ExternalState;
        use std::time::Duration;

        let guard = petritype::Guard::function("daytime", ("ready",), |_: &u32| true);
        let names = [String::from("rush")];
        let rows = |external: Option<&ExternalState>| {
            let rows = transition_rows(
                "Tick",
                1,
                1,
                &PriorityInfo::default(),
                Some(guard.info()),
                external,
                &names,
            );
            (transition_label(&rows), transition_tooltip(&rows))
        };
        let (label, tooltip) = rows(None);
        assert_eq!(label, "Tick\n[daytime]\n<rush>");
        assert!(!tooltip.contains("external"), "{tooltip}");

        let what = "its guard, a filter or its priority reads what the net does not hold, \
                    so the net asks again rather than keeping the answer";
        let marked = |external: ExternalState, row: &str| {
            let (label, tooltip) = rows(Some(&external));
            assert_eq!(label, format!("Tick\n[daytime]\n{row}\n<rush>"));
            assert_eq!(
                tooltip,
                format!(
                    "Tick: the transition's name\n\
                     [daytime]: guard, which must pass for the transition to be enabled\n\
                     {row}: {what}\n\
                     <rush>: parameters the body reads"
                )
            );
        };
        marked(ExternalState::new(), "reads external state");
        marked(
            ExternalState::new().what("the clock"),
            "reads external state: the clock",
        );
        marked(
            ExternalState::new()
                .what("the clock")
                .recheck_every(Duration::from_secs(1)),
            "reads external state: the clock, rechecked every 1s",
        );
        marked(
            ExternalState::new().recheck_every(Duration::from_millis(1500)),
            "reads external state, rechecked every 1.5s",
        );
    }

    /// A recheck interval is drawn in seconds, with no trailing zeros.
    #[test]
    fn an_interval_is_drawn_in_seconds() {
        use std::time::Duration;
        assert_eq!(seconds(Duration::from_secs(1)), "1s");
        assert_eq!(seconds(Duration::from_secs(90)), "90s");
        assert_eq!(seconds(Duration::from_millis(500)), "0.5s");
        assert_eq!(seconds(Duration::from_millis(1250)), "1.25s");
    }

    /// The caption under a net: its selector by name where it has one,
    /// else its tie-break where it is not first declared, else none.
    #[test]
    fn a_caption_says_how_a_net_settles_a_conflict_where_it_departs_from_the_default() {
        assert_eq!(caption(TieBreak::FirstDeclared, None), None);
        assert_eq!(
            caption(TieBreak::LastDeclared, None).as_deref(),
            Some("ties: last declared")
        );
        assert_eq!(
            caption(TieBreak::RoundRobin, None).as_deref(),
            Some("ties: round robin")
        );
        for tie_break in [
            TieBreak::FirstDeclared,
            TieBreak::LastDeclared,
            TieBreak::RoundRobin,
        ] {
            assert_eq!(
                caption(tie_break, Some("prefer_reject")).as_deref(),
                Some("selector: prefer_reject"),
                "the selector alone, since the tie-break is not used"
            );
        }
    }

    #[test]
    fn record_text_escapes_what_a_record_or_the_quotes_give_a_meaning() {
        assert_eq!(record_text("Level 3"), "Level 3");
        assert_eq!(
            record_text(r#"a{b}c|d<e>f"g\h"#),
            r#"a\{b\}c\|d\<e\>f\"g\\h"#
        );
        assert_eq!(record_text("Lobby\n3"), "Lobby\\n3");
    }

    #[test]
    fn escaping_covers_quotes_backslashes_and_newlines() {
        assert_eq!(escape("plain"), "plain");
        assert_eq!(escape("a\"b"), "a\\\"b");
        assert_eq!(escape("a\\b"), "a\\\\b");
        assert_eq!(escape("a\nb"), "a\\nb");
        // A `Debug`-printed string arrives already escaped once, and is
        // escaped again on the way into DOT: `q"\` debug-prints as the seven
        // characters `"q\"\\"`, and every backslash and quote in them doubles.
        assert_eq!(format!("{:?}", "q\"\\"), r#""q\"\\""#);
        assert_eq!(escape(r#""q\"\\""#), r#"\"q\\\"\\\\\""#);
    }

    /// A tab is four spaces, a carriage return a line break, with a line
    /// feed one line break, and a NUL is left out: in a quoted label and in
    /// a record's field alike.
    #[test]
    fn a_tab_a_carriage_return_and_a_nul_are_made_drawable() {
        assert_eq!(drawable("a\tb"), "a    b");
        assert_eq!(drawable("a\rb\r\nc\n\rd"), "a\nb\nc\n\nd");
        assert_eq!(drawable("a\0b"), "ab");
        assert_eq!(escape("a\r\tb\0"), "a\\n    b");
        assert_eq!(escape("one\r\ntwo"), "one\\ntwo");
        assert_eq!(record_text("Lobby\t3\r\n\0"), "Lobby    3\\n");
        assert_eq!(drawable("plain"), "plain");
    }

    #[test]
    fn a_transition_label_names_its_parameters_in_angle_brackets() {
        assert_eq!(transition_label_of("Fetch", 1, &[]), "Fetch");
        let names = [String::from("api_token"), String::from("cfgs")];
        assert_eq!(
            transition_label_of("Fetch", 1, &names),
            "Fetch\n<api_token, cfgs>",
        );
        // Angle brackets need no escaping in a plain label: only a quote,
        // a backslash and a line break are escaped.
        assert_eq!(
            escape(&transition_label_of("Fetch", 1, &names)),
            "Fetch\\n<api_token, cfgs>",
        );
    }

    /// Auto-concurrency above 1 is a line of its own straight after the
    /// name, before the guard and the parameters; at 1 there is none.
    #[test]
    fn auto_concurrency_above_one_is_a_line_after_the_name() {
        let names = [String::from("rush")];
        assert_eq!(transition_label_of("Cook", 3, &names), "Cook\n×3\n<rush>");
        assert_eq!(transition_label_of("Cook", 2, &[]), "Cook\n×2");
        assert_eq!(transition_label_of("Cook", 1, &[]), "Cook");
    }

    /// The tooltip has a line for each row the box has, in its order, each
    /// starting with what the row shows; a plain transition's is its name
    /// line alone.
    #[test]
    fn a_transition_tooltip_says_what_each_row_of_its_box_is() {
        assert_eq!(tooltip_of("Cook", 1, &[]), "Cook: the transition's name");
        let names = [String::from("rush"), String::from("heat")];
        assert_eq!(
            tooltip_of("Cook", 3, &names),
            "Cook: the transition's name\n\
             ×3: auto-concurrency, up to 3 firings in flight at once\n\
             <rush, heat>: parameters the body reads",
        );
        assert_eq!(
            tooltip_of("Cook", 2, &[]),
            "Cook: the transition's name\n\
             ×2: auto-concurrency, up to 2 firings in flight at once",
        );
        // Each tooltip line starts with its label line.
        let rows = transition_rows("Cook", 3, 1, &PriorityInfo::default(), None, None, &names);
        let label = transition_label(&rows);
        let tooltip = transition_tooltip(&rows);
        assert_eq!(label.lines().count(), tooltip.lines().count());
        for (row, line) in label.lines().zip(tooltip.lines()) {
            assert!(line.starts_with(&format!("{row}: ")), "{line}");
        }
        // Escaped as a label is, a quote in the name and the line breaks.
        assert_eq!(
            escape(&tooltip_of("Say \"hi\"", 2, &[])),
            "Say \\\"hi\\\": the transition's name\\n\
             ×2: auto-concurrency, up to 2 firings in flight at once",
        );
    }

    #[test]
    fn a_highlight_recolours_an_arc_without_reshaping_it() {
        let dashed = vec![
            String::from("style=dashed"),
            String::from("color=dimgray"),
            String::from("arrowhead=normal"),
            String::from("penwidth=1"),
        ];
        assert_eq!(
            join_attrs(dashed.clone(), None),
            "style=dashed, color=dimgray, arrowhead=normal, penwidth=1",
        );
        assert_eq!(
            join_attrs(dashed, Some("magenta")),
            "style=dashed, color=magenta, arrowhead=normal, penwidth=2",
        );
    }
}
