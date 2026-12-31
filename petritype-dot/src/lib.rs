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
//! | place | `shape=oval, style=filled, fillcolor=deepskyblue, color=black, penwidth=1`; the label is the place name; then its limits, each on a line of its own where declared, `capacity 5` for its [capacity](petritype::NetBuilder::capacity) and `keeps 2` for its [minimum](petritype::NetBuilder::minimum), and `completed: at least 4, at most 9` or `completed: at most 0 where mark = "lost"` for each [completion criterion](petritype::NetBuilder::completion_criterion) on it; then, for a place with a capacity that has tokens out with a firing or room reserved for tokens coming ([`Net::holding`]), one line `3 here, 1 out, 1 coming`, a part that is 0 left out; then one line per token |
//! | [quantitative place](petritype::NetBuilder::quantitative_place) | `shape=circle`; the label is the place name, `whole` or `real`, `capacity 2.0` and `keeps 0.5` where declared, its completion criteria as at any place, and its number, or `1.2 here, 0.5 out, 0.3 coming` where it has a capacity and firings hold some; where it has a capacity it fills from its minimum to it, `fillcolor="deepskyblue;0.35:white", gradientangle=90`, and is white where it has none |
//! | transition | `shape=box, style=filled, fillcolor=lightgreen, color=black, penwidth=1`; straight under its name `×3`, its [auto-concurrency](petritype::TransitionBuilder::auto_concurrency), when it is above 1; then its [batch firing](petritype::TransitionBuilder::batch), `batch`, or with a bound `batch 5..any`, `batch 1..10` or `batch 5..10`; then `10 per thread`, how many calls of its transition function [count as one thread](petritype::TransitionBuilder::per_thread) against the thread limit, when it is not 1; then its [priority](petritype::priority) in words, `priority 5` for a number other than 0 and `priority urgency` for a function named `urgency`; then its [binding function](petritype::binding_function), `binding heaviest_two` for a designer's named `heaviest_two`, `binding declaration order`, `binding even shares`, or `binding parcels as much as fits`, or `binding heaviest_first cut to limits` for a designer's whose answer is [cut](petritype::BindingFunction::cut_to_limits); then its [guard](petritype::Guard) as one bracketed line, as coloured Petri nets draw one, never cut short: `[parcel.zone = van.zone and fits]`, a `same_key` as `arc.key = arc.key`, a designer's guard by its name, `all_of` joined by `and` with an inner one in round brackets; then `placement route` for a transition with a [placement function](petritype::PlacementFunction) named `route`; then `reads external state` for a transition that [declares](petritype::TransitionBuilder::reads_external_state) one of its functions reads what the net does not hold, with `: the clock` when it says what and `, rechecked every 1s` when it says how often; then its [timing](petritype::timing) as it writes itself, `after 30s`, `every 5min`, `every 1min from 2027-01-15T00:00:07.000Z`, `daily at 08:00 +01:00`, a designer's function by its name and a parameter in angle brackets, `after <wait>`; then its [net-time deadline](petritype::TransitionBuilder::net_time_deadline) as `lands by` and the same words, `lands by after 5min`, `lands by daily at 17:00 +00:00`, `lands by <name>` for a designer's function; then, for a transition of more than 1 [try](petritype::TransitionBuilder::tries), `tries 3,` and its [wait between tries](petritype::TransitionBuilder::wait_between_tries): `at once` for a wait of 0, `waits 30s`, `waits 1s doubling`, `waits until every 5min`, `waits until daily at 08:00 +01:00`, `waits` and a designer's function by its name; then `switched off when failed` for a transition [so declared](petritype::TransitionBuilder::switched_off_when_failed); then `waits for launch` for a transition whose firings [wait for their launch](petritype::TransitionBuilder::waits_for_launch); a last line `<paused>` or `<lower, upper>` names the net [parameters](petritype::Param) its transition function is handed, in the function's order, so square brackets mean its guard alone. A `tooltip` has a line for each row the box has, in its order, starting with what the row shows: `Cook: the transition's name`, `×3: auto-concurrency, up to 3 firings reserved, in flight or between tries at once`, `batch 5..10: batch firing: each firing does the transition as many times as fit, from 5 to 10, as one firing`, `10 per thread: 10 calls of its transition function count as one thread against the thread limit, each running on a thread of its own`, `priority 5: holds back transitions of lower priority in this net`, `binding heaviest_two: binding function, which says what a firing takes from each arc marked chosen`, `[open]: guard, which must pass for the transition to be enabled`, `placement route: placement function, which says along which output arc each token goes and in what order they land`, `reads external state: the clock: its guard, a filter, its priority or its binding function reads what the net does not hold, so the net asks again rather than keeping the answer`, `after 30s: timing: due then, counted from the instant it became enabled, and firable no sooner`, `lands by after 5min: net-time deadline: each firing must have landed by then, counted from its launch, or it fails`, `tries 3, waits 1s doubling: tries: a firing's function is started up to 3 times, each try after one that failed or ran out of its real-time limit once the wait is over`, `switched off when failed: a firing that fails, a cancel excepted, switches the transition off`, `waits for launch: a firing chosen is reserved, its tokens taken, and its transition function runs once it is launched`, or, of a transition with [no transition function](petritype::NetBuilder::transition_no_function), of which the box says nothing else, `waits for launch: a firing chosen is reserved, its amounts and tokens taken, and lands once it is launched`, `<rush>: parameters the transition function reads`. A length, a recheck's interval as a timing's, is written by [`Timing::length_words`](petritype::Timing::length_words): `2h`, `5min`, `90s`, `1500ms`, `0.5ms`, `0s` |
//! | transition, in flight | `fillcolor=gold, color=darkorange, penwidth=2` (this one is *working*) |
//! | transition, a firing reserved and none in flight | `fillcolor=lightgoldenrod1`: it waits for someone to [launch](petritype::Net::launch) it and is not working; a highlight outlines it as any other |
//! | transition, switched off | `fillcolor=lightgray, style="filled,dashed"` (*new*: the Python renderer had no switched-off state) |
//! | highlighted node | `color=magenta` (`color=red` for a failure), `penwidth=2` on a place and `3` on a transition; an in-flight transition keeps its gold, as in Python |
//! | input arc, the head at the transition: what it does | an arc that takes or reads keeps Graphviz's arrowhead; an [`InhibitorArc`](petritype::InhibitorArc), the literature's small circle, `arrowhead=odot`; an arc of a kind this version does not know, `arrowhead=none, headlabel="?"` |
//! | input arc, the line: whether tokens stay, and whether there is a filter | `color=black` for an arc that takes; `style=dotted, color=dimgray` for one whose tokens stay, a read and an inhibitor arc; `style=dashed` for an arc with a [filter](petritype::TakeArc::filter), in the same colours (Graphviz has no line of dashes and dots by turns, so a read with a filter is dashed in the read's grey); `penwidth=1` |
//! | input arc, the tail at the place: how many | nothing for a take or a read arc of one token; `taillabel="<n>"` for one that declares a [list](petritype::TakeArc::list_of), a 1 included, so that a number means the transition function is handed a list, and for an inhibitor arc's count above 1; `dir=both, arrowtail=obox`, a hollow square, for a [`ResetArc`](petritype::ResetArc) or a [`SurveyArc`](petritype::SurveyArc) with no least; `dir=both, arrowtail=box`, a filled square, for one with a least, and a least above 1 as `taillabel="<n>"` beside the square, since Graphviz cannot write inside it, or, for one with a [most](petritype::ResetArc::at_most), both limits, `taillabel="0..5"`, a net parameter in angle brackets, `taillabel="2..<load>"`; for an arc that [cancels what is reserved](petritype::TakeArc::cancels_reserved), `cancels reserved` on a line of its own above any number, `taillabel="cancels reserved"` or `taillabel="cancels reserved\n3"`; for an arc its transition's [binding function](petritype::binding_function) decides, `chosen` on a line of its own below `cancels reserved` and above any number, `taillabel="chosen\n2"`, with `tooltip="chosen: the transition's binding function chooses the tokens it takes"`; for an arc whose filter, or one it joins, is [nothing in flight inside](petritype::Filter::nothing_in_flight_inside), `nothing in flight inside` on a line of its own below those and above any number |
//! | an arc that moves a fixed [amount](petritype::TransitionBuilder::amount_arc) at a quantitative place | as an arc of tokens that takes or produces: `color=black, penwidth=1`, and at the place the amount where it is not 1, `taillabel="0.5"` where it is taken and `headlabel="0.5"` where it is put |
//! | an arc that [leaves its amount](petritype::QuantityRef::put_by_function) to the transition function | as an arc of tokens that is produced: `color=black, penwidth=1`, and at the place its least and its most as the place keeps them, `headlabel="0..2"`, `headlabel="0.0..2.0"`, the least also where it declares none, and `headlabel="0..any"`; a limit that is a net parameter in angle brackets, `headlabel="0..<load>"`; `rechecked when landing` on a line of its own above them where they are checked again as a firing lands |
//! | an arc whose amount a [binding function gives](petritype::QuantityRef::take_named) | as an arc of tokens that takes or produces, and at the place the amount's name, with the arc's least and its most where it declares a least above 0 or a most: `taillabel="extent"`, `taillabel="extent 0..5"`, `headlabel="extent 2..any"`, a limit that is a net parameter in angle brackets, `extent <few>..<load>` |
//! | an arc that reads, surveys or is inhibited by an amount there | as such an arc of tokens: `style=dotted, color=dimgray`, `arrowhead=normal` or, inhibited, `arrowhead=odot`, `penwidth=1`; the amount read or inhibiting as one taken; for a survey `dir=both, arrowtail=obox`, a hollow square, or, with a least, `arrowtail=box`, a filled one, and that least as `taillabel="0.5"` beside it, also 0 and 1. Of the arcs of one transition that take, read and survey at one place each has its name written, as arcs of tokens have |
//! | an input arc that names the places it [reaches](petritype::TakeArc::reaching) | drawn as any arc that takes, with no words: what its transition function changes is drawn as arrows at the place it takes from |
//! | a place that holds nets, which an arc that reaches takes from | `shape=Mrecord`, its fill, style and outline as a place's: one box with rounded corners, its label a record with the place's label as the title and a cell for each place of the carried nets that a reach of any arc at that place names, in the order first named, showing that place's name; the cells are named `reach0`, `reach1`, ... by position, and for a port of a subnet place that holds nets, inside the port's cell, `port<k>reach0`, ... |
//! | a reach entry: what the transition function puts | an arrow from the transition to the entry's cell, `color=black, penwidth=1, headport=reach<k>`, with `headlabel` as an output arc of the same numbers writes it: `passes on <arc>` where it passes on, then its count where it is not the default; a name alone, which puts any number, `0..any`; none for an entry that states a removal alone, which puts none |
//! | a reach entry: what the transition function removes | an arrow from the entry's cell to the transition, `color=black, penwidth=1, tailport=reach<k>`, with `taillabel` its number where it is not exactly one, `2`, `0..2`, `1..any`; none for an entry that states no removal |
//! | output arc | `color=black, penwidth=1`; its name is the inspector's to show, but where it shares its place (below) |
//! | output arc, the head at the place: how many, and whose | nothing for an arc of one new token; for an arc that [passes on](petritype::OutputArc::passing_on), `headlabel="passes on <arc>"`; under it, on a line of its own, the [count](petritype::OutputCount) where it is not the default (for an arc that passes on, as many as its input arc took, or 1 where that arc takes 1): `3`, `as many as parcels`, `0..1`, `2..12`, `1..any`, `0..as many as parcels` |
//! | an arc that shares its place with another arc of its transition in the same direction | its name written at it, `label="<name>"`: an arc that takes or reads beside another that takes or reads, an output arc beside another output arc into the place; an inhibitor arc is neither counted nor named, and every other arc carries no `label` |
//! | highlighted arc | both its ends highlighted: the kind's shape is kept and its `color` and `penwidth` become `magenta`/`red` and `2` |
//! | [subnet place](petritype::NetBuilder::subnet_place) | `shape=Mrecord, style=filled, fillcolor=lightskyblue, color=black, penwidth=1`: one box with rounded corners, its label a record with the place's name as the title and a cell per port, in the subnet's order, showing the port's name, its limits as a place writes them, and its count; the cells are named `port0`, `port1`, ... by position, and the ports are not drawn as nodes of their own. Where an arc reads the whole subnet the title is a cell too, named `whole` |
//! | highlighted subnet place | when the firing touched one of its ports, `color=magenta` (`red` for a failure) and `penwidth=2`, as a place |
//! | arc on a port, from outside | as its kind draws it, ending at the port's cell: `tailport=port<k>` for an input arc, `headport=port<k>` for an output arc |
//! | read arc that names the [whole subnet](petritype::ReadArc#a-whole-subnet) | as a read arc, ending at the head of the subnet's box, where its name is: `tailport=whole` |
//! | port place, in the drawing of the net that marks it (a subnet, a net a token carries, or the net drawn) | as a place, with `style="filled,dotted"`: one dotted ring, the border where tokens come in from outside, as the Python renderer draws it |
//! | place of a net [declared exposed](petritype::NetBuilder::exposed), whichever net is drawn | as a place, with `style="filled,dashed"`: a dashed outline, the place still filled, for a net that takes tokens from outside at every place, as the Python renderer draws it. A port of an exposed net is dotted, as a port is anywhere, and never dashed as well. A subnet place's box is drawn as before; the subnet's own drawing shows whether the subnet is exposed |
//! | the net, settling a conflict its own way | one caption line under the drawing, the graph's `label` with `labelloc=b`, written last: `selector: prefer_reject` for a net with a [selector](petritype::NetBuilder::selector), whose tie-break is then not used, else `ties: last declared` or `ties: round robin` for its [tie-break](petritype::TieBreak); nothing for first declared with no selector |
//! | [group](petritype::NetBuilder::group) | a Graphviz cluster, `subgraph cluster_<n>` with `n` its position in declared order, `label` the group's name and `style=dotted`: a dotted frame round the group's places, a subnet place with its box, and then its transitions. The clusters follow the nodes in no group, in declared order. The frame is dotted, as in the Python renderer, so that it is not taken for an exposed net's places at a glance: of Graphviz's two patterns an exposed net's places take the longer dashes, and a frame and a port the dots |
//!
//! The marks of a way in are kept light: a port is one dotted ring, an exposed
//! net's place a dashed one, a group a dotted frame. With little visual
//! noise, a firing being outlined and tokens moving stay what catches the
//! eye. And only a nested net looks nested: a second ring on a port would
//! read as a place inside a place. Highlighting composes with each mark,
//! changing only `color` and `penwidth`.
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
//! renderer's included. Each part of an input arc says one thing: the head
//! what the arc does, the line whether its tokens stay and whether it has a
//! filter, and the tail how many, at most one number and no words. What the
//! transition function of an arc that reaches into the nets its tokens
//! carry changes there is drawn as arrows between its transition and cells
//! of the place it takes from, one cell for each place it changes, their
//! direction the movement: to the cell for what the transition function
//! puts, from it for what it removes, each with its number as an arc writes
//! one and no sign. A bare number is exact and a number with a square is a
//! least, and a number is always in the full colour, so it can be read on a
//! faint line. An output arc says at its head how many tokens it carries
//! where that is not one, and the input arc whose tokens it passes on, in
//! the words both libraries write, so that a token that keeps its identity
//! is told from a new one. An inhibitor arc takes nothing, so its line is a
//! read's: one rule for every line, over the literature's solid line. What
//! a filter is, an inspector says. Not taken: the literature's double
//! arrowhead for a reset arc, which says nothing for an arc that reads all,
//! and puts "how many" on the end that says what the arc does.
//!
//! A guard is one bracketed line under its transition's name, as coloured
//! Petri nets draw one, never cut short; a designer's guard is shown by its
//! name, which is why it has one. Square brackets mean the guard alone, so
//! the parameters a transition function is handed are named in angle
//! brackets: a name says more than a type, such as a whole number, which
//! was once written there.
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

use std::collections::{HashMap, HashSet};
use std::fmt::{self, Write as _};

use petritype::{
    AmountArcDoes, AmountArcInfo, AmountDoes, AnyLevel, ArcInfo, ArcKind, AtMost, Batch,
    BindingBound, BindingFunction, BindingFunctionInfo, CompletionCriterion, Count, Does, Event,
    ExternalState, Filter, FiringAmount, GuardInfo, Holding, Net, OutputCount, PlaceId, PlaceInfo,
    PriorityInfo, Reach, Removal, Runs, Snapshot, TieBreak, Timing, TokenId, TransitionId,
    TransitionInfo,
};

mod criterion;
mod quantity;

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
/// that disagrees with itself is drawn as far as it agrees, in these ways:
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
    /// with a dashed outline. The default is false, as a net is encapsulated
    /// unless its definition says otherwise, so a source of one's own that
    /// draws an exposed net says so.
    fn is_exposed(&self) -> bool {
        false
    }

    /// How the net breaks ties: [`Net::tie_break`]. A
    /// net that departs from the default, first declared, says so in a
    /// caption under it. The default is first declared, so a source of
    /// one's own that draws another says so.
    fn tie_break(&self) -> TieBreak {
        TieBreak::FirstDeclared
    }

    /// The name of the net's selector, `None` for a net without one:
    /// [`Net::selector_name`]. A net with one says so in
    /// a caption under it, in place of its tie-break, which it does not
    /// use. The default is none.
    fn selector_name(&self) -> Option<&str> {
        None
    }

    /// The completion criteria the net declares: [`Net::completion_criteria`]. Each is
    /// a line at the place it names. The default is none.
    fn completion_criteria(&self) -> &[CompletionCriterion] {
        &[]
    }

    /// The ids of a place's tokens, oldest first: [`Net::tokens`] without the
    /// values.
    fn token_ids(&self, place: PlaceId) -> impl Iterator<Item = TokenId>;

    /// One token rendered with its type's `Debug`, already truncated:
    /// [`Net::label`].
    fn label(&self, place: PlaceId, token: TokenId) -> Option<String>;

    /// What a place holds against its capacity, the firings in flight
    /// counted: [`Net::holding`]. A place with a capacity that has tokens
    /// out or coming says so under its limits. The default is `None`,
    /// nothing in flight to tell, as for a [`Snapshot`].
    fn holding(&self, place: PlaceId) -> Option<Holding> {
        let _ = place;
        None
    }

    /// The level of a quantitative place, `None` for any other place, and by
    /// default.
    #[doc(hidden)]
    fn quantity(&self, place: PlaceId) -> Option<AnyLevel> {
        let _ = place;
        None
    }

    /// The arcs on quantitative places, none by default.
    #[doc(hidden)]
    fn amount_arcs(&self) -> Vec<AmountArcInfo> {
        Vec::new()
    }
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

    fn completion_criteria(&self) -> &[CompletionCriterion] {
        Net::completion_criteria(self)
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

    fn holding(&self, place: PlaceId) -> Option<Holding> {
        Some(Net::holding(self, place))
    }

    fn quantity(&self, place: PlaceId) -> Option<AnyLevel> {
        Net::any_level(self, place)
    }

    fn amount_arcs(&self) -> Vec<AmountArcInfo> {
        Net::amount_arcs(self).collect()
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

    fn completion_criteria(&self) -> &[CompletionCriterion] {
        Snapshot::completion_criteria(self)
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

    fn quantity(&self, place: PlaceId) -> Option<AnyLevel> {
        Snapshot::any_level(self, place)
    }

    fn amount_arcs(&self) -> Vec<AmountArcInfo> {
        Snapshot::amount_arcs(self).collect()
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
    /// - [`Reserved`](Event::Reserved): the transition and the places it
    ///   took or read from. The firing waits for its launch.
    /// - [`Launched`](Event::Launched): the transition and the places it
    ///   took or read from, none for a firing that was reserved, whose
    ///   [`Reserved`](Event::Reserved) named them. The firing is in flight,
    ///   and the transition will also draw itself gold.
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
        let (transition, touched, amounts, failed): (_, Vec<PlaceId>, &[FiringAmount], _) =
            match event {
                // A reservation takes its tokens; a launch of one takes none.
                Event::Reserved {
                    transition,
                    tokens,
                    amounts,
                    ..
                } => (
                    *transition,
                    tokens.iter().map(|t| t.place).collect(),
                    amounts,
                    false,
                ),
                Event::Launched {
                    transition,
                    tokens,
                    amounts,
                    ..
                } => (
                    *transition,
                    tokens.iter().flatten().map(|t| t.place).collect(),
                    amounts,
                    false,
                ),
                Event::Landed {
                    transition,
                    produced,
                    amounts,
                    ..
                } => (
                    *transition,
                    produced.iter().map(|t| t.place).collect(),
                    amounts,
                    false,
                ),
                Event::Failed {
                    transition,
                    put_back,
                    amounts,
                    ..
                } => (
                    *transition,
                    put_back.iter().map(|t| t.place).collect(),
                    amounts,
                    true,
                ),
                _ => return None,
            };
        // An event tells every amount of its firing: a landing's are those it
        // put, a failure's those it gave back, and any other's those it took or
        // reads, as its tokens are.
        let does: &[AmountDoes] = match event {
            Event::Landed { .. } => &[AmountDoes::Put],
            Event::Failed { .. } => &[AmountDoes::Take],
            _ => &[AmountDoes::Take, AmountDoes::Read],
        };
        let amounts = amounts.iter().filter(|amount| does.contains(&amount.does));
        let mut places: Vec<PlaceId> = Vec::new();
        for place in touched
            .into_iter()
            .chain(amounts.map(|amount| amount.place))
        {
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
    // The subnet places whose whole subnet an arc reads: such an arc ends at the head of
    // the subnet's box, where its name is.
    let read_whole = read_whole(source);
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
    let reached = reach_cells(source);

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
            writeln!(
                out,
                "  {}",
                place_node(source, style, &reached, (index, id, info))
            )?;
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
                writeln!(
                    out,
                    "    {}",
                    place_node(source, style, &reached, (index, id, info))
                )?;
            }
        }
        for (index, (id, info)) in source.transitions().enumerate() {
            if info.group == Some(name) {
                writeln!(out, "    {}", transition_node(style, index, id, info))?;
            }
        }
        writeln!(out, "  }}")?;
    }

    // The input arcs that take exactly one token, by transition and name,
    // with a list of 1 or none: an output count of 1 on an arc that passes
    // such an arc's token on is its default.
    let takes_one: Vec<(TransitionId, String)> = source
        .arcs()
        .filter_map(|arc| match arc {
            ArcInfo::Input {
                name,
                transition,
                kind:
                    ArcKind {
                        does: Does::Take,
                        count,
                    },
                ..
            } if count.weight() == Some(1) => Some((transition, name)),
            _ => None,
        })
        .collect();
    // The input arcs each transition's binding function decides, by
    // transition and name: each writes `chosen` at its tail.
    let chosen: Vec<(TransitionId, &str)> = source
        .transitions()
        .flat_map(|(transition, info)| {
            info.input_names
                .iter()
                .zip(info.chosen_by_binding_function)
                .filter(|(_, chosen)| **chosen)
                .map(move |(name, _)| (transition, name.as_str()))
        })
        .collect();
    // The words of the limits of each arc of every token, by transition and
    // name, as declared.
    let limits: Vec<(TransitionId, &str, String)> = source
        .transitions()
        .flat_map(|(transition, info)| {
            let declared = info.at_least.iter().zip(info.at_most);
            let arcs = info.input_names.iter().zip(declared);
            arcs.filter_map(move |(name, (least, most))| {
                let words = limits_words(least.as_ref()?, most.as_ref())?;
                Some((transition, name.as_str(), words))
            })
        })
        .collect();
    // Of each transition, the arcs that take or read on each place, and the
    // output arcs into it: an arc that shares its place with another of its
    // transition in the same direction has its name written at it. An
    // inhibitor arc is neither counted nor named.
    let mut sharing: HashMap<(TransitionId, PlaceId, bool), usize> = HashMap::new();
    for arc in source.arcs() {
        match arc {
            ArcInfo::Input {
                place,
                transition,
                kind,
                ..
            } if matches!(kind.does, Does::Take | Does::Read) => {
                *sharing.entry((transition, place, true)).or_default() += 1;
            }
            ArcInfo::Output {
                transition, place, ..
            } => *sharing.entry((transition, place, false)).or_default() += 1,
            _ => {}
        }
    }
    let named = |transition: TransitionId, place: PlaceId, input: bool, name: &str| {
        if sharing
            .get(&(transition, place, input))
            .is_some_and(|&arcs| arcs > 1)
        {
            format!(", label=\"{}\"", escape(name))
        } else {
            String::new()
        }
    };
    for arc in source.arcs() {
        // The arrows of an input arc's reach, drawn after the arc itself.
        let mut arrows: Vec<(String, String, String)> = Vec::new();
        let drawn = match arc {
            ArcInfo::Input {
                name,
                place,
                transition,
                kind,
                filter,
                reaches,
                cancels_reserved,
                ..
            } => {
                let lit = style.highlights_place(place) && style.highlights_transition(transition);
                let (Some((node, cell)), Some(to)) = (end(place), transitions.get(&transition))
                else {
                    continue;
                };
                let takes_one = |arc: &str| {
                    takes_one
                        .iter()
                        .any(|(t, name)| *t == transition && name == arc)
                };
                let highlight = lit.then(|| style.colour());
                let decided = chosen
                    .iter()
                    .any(|&(t, arc)| t == transition && arc == name);
                let mut attrs = input_attrs(
                    kind,
                    (filter.as_ref(), cancels_reserved, decided),
                    limits
                        .iter()
                        .find(|(t, arc, _)| *t == transition && *arc == name)
                        .map(|(_, _, words)| words.as_str()),
                    highlight,
                );
                if matches!(kind.does, Does::Take | Does::Read) {
                    attrs.push_str(&named(transition, place, true, &name));
                }
                if let Some(cell) = cell {
                    attrs.push_str(&format!(", tailport=port{cell}"));
                } else if read_whole.contains(&place) {
                    attrs.push_str(", tailport=whole");
                }
                let names = reached.get(&place).map_or(&[][..], Vec::as_slice);
                for reach in &reaches {
                    let Some(at) = names.iter().position(|name| *name == reach.place) else {
                        continue;
                    };
                    let port = reach_port(cell, at);
                    let (puts, removes) = reach_arrows(reach, &takes_one, highlight);
                    if let Some(mut attrs) = puts {
                        attrs.push_str(&format!(", headport={port}"));
                        arrows.push((format!("t{to}"), format!("p{node}"), attrs));
                    }
                    if let Some(mut attrs) = removes {
                        attrs.push_str(&format!(", tailport={port}"));
                        arrows.push((format!("p{node}"), format!("t{to}"), attrs));
                    }
                }
                Some((format!("p{node}"), format!("t{to}"), attrs))
            }
            ArcInfo::Output {
                name,
                transition,
                place,
                count,
                passes_on,
                ..
            } => {
                let lit = style.highlights_place(place) && style.highlights_transition(transition);
                let (Some((node, cell)), Some(from)) = (end(place), transitions.get(&transition))
                else {
                    continue;
                };
                let passes_on_one = passes_on.as_ref().is_some_and(|arc| {
                    takes_one
                        .iter()
                        .any(|(t, name)| *t == transition && name == arc)
                });
                let mut attrs = output_attrs(
                    &count,
                    passes_on.as_deref(),
                    passes_on_one,
                    lit.then(|| style.colour()),
                );
                attrs.push_str(&named(transition, place, false, &name));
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
        for (from, to, attrs) in arrows {
            writeln!(out, "  {from} -> {to} [{attrs}];")?;
        }
    }

    // The arcs of an amount, drawn as those of tokens that do the same are. No
    // place has arcs of both, so those that share one are counted apart.
    let amount_arcs = source.amount_arcs();
    let hands = |arc: &AmountArcInfo| {
        matches!(
            arc.does,
            AmountArcDoes::Take | AmountArcDoes::Read | AmountArcDoes::Survey
        )
    };
    for arc in &amount_arcs {
        let lit = style.highlights_place(arc.place) && style.highlights_transition(arc.transition);
        let (Some((node, cell)), Some(at)) = (end(arc.place), transitions.get(&arc.transition))
        else {
            continue;
        };
        let highlight = lit.then(|| style.colour());
        let mut attrs = quantity::arc_attrs(arc, highlight);
        let beside = |other: &&AmountArcInfo| {
            (other.transition, other.place) == (arc.transition, arc.place) && hands(other)
        };
        if hands(arc) && amount_arcs.iter().filter(beside).count() > 1 {
            attrs.push_str(&format!(", label=\"{}\"", escape(&arc.name)));
        }
        let puts = arc.does == AmountArcDoes::Put;
        if let Some(cell) = cell {
            let end = if puts { "headport" } else { "tailport" };
            attrs.push_str(&format!(", {end}=port{cell}"));
        }
        if puts {
            writeln!(out, "  t{at} -> p{node} [{attrs}];")?;
        } else {
            writeln!(out, "  p{node} -> t{at} [{attrs}];")?;
        }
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
/// tokens; a place that holds nets with a cell for each place of theirs
/// that a reach of its arcs names (`reached`), a box with rounded corners;
/// a circle for a quantitative place; or a subnet place's box with a cell per
/// port.
fn place_node(
    source: &impl DotSource,
    style: &Style,
    reached: &HashMap<PlaceId, Vec<String>>,
    (index, id, info): (usize, PlaceId, PlaceInfo<'_>),
) -> String {
    if info.subnet {
        let ports: Vec<(PlaceId, PlaceInfo<'_>, &[String])> = source
            .places()
            .filter(|(_, port)| port.port_of == Some(id))
            .map(|(port, info)| {
                let names = reached.get(&port).map_or(&[][..], Vec::as_slice);
                (port, info, names)
            })
            .collect();
        // Outlined when the firing touched one of its ports or read the whole subnet.
        let touched = |port: PlaceId| style.highlights_place(port);
        let (colour, penwidth) = if touched(id) || ports.iter().any(|&(port, ..)| touched(port)) {
            (style.colour(), 2)
        } else {
            ("black", 1)
        };
        return format!(
            "p{index} [shape=Mrecord, style=filled, fillcolor=lightskyblue, \
             color={colour}, penwidth={penwidth}, label=\"{}\"];",
            subnet_label(source, style, (id, info.name), &ports),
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
    // A quantitative place: a circle that fills as a level where it declares
    // a capacity.
    if let Some(level) = source.quantity(id) {
        let mut label = vec![info.name.to_owned()];
        label.extend(quantity::lines(
            &level,
            true,
            criterion_lines(source, id),
            style.show_tokens,
        ));
        return format!(
            "p{index} [shape=circle, style={node_style}, {}, color={colour}, penwidth={penwidth}, \
             label=\"{}\"];",
            quantity::fill(&level),
            escape(&label.join("\n")),
        );
    }
    // A place that holds nets, with a cell for each place of theirs its arcs
    // reach, at which the arrows of what a transition function puts and
    // removes end.
    if let Some(names) = reached.get(&id) {
        return format!(
            "p{index} [shape=Mrecord, style={node_style}, fillcolor=deepskyblue, \
             color={colour}, penwidth={penwidth}, label=\"{{{}|{{{}}}}}\"];",
            record_text(&place_label(source, style, id, &info)),
            reach_fields(None, names),
        );
    }
    format!(
        "p{index} [shape=oval, style={node_style}, fillcolor=deepskyblue, \
         color={colour}, penwidth={penwidth}, label=\"{}\"];",
        escape(&place_label(source, style, id, &info)),
    )
}

/// Each place of the nets the tokens of a place hold that a reach of an
/// input arc taking from it names, by that place, in the order first named:
/// arc by arc as the source lists them, then entry by entry. A port of a
/// subnet place is keyed by the place the outer net has for it.
fn reach_cells(source: &impl DotSource) -> HashMap<PlaceId, Vec<String>> {
    let mut cells: HashMap<PlaceId, Vec<String>> = HashMap::new();
    for arc in source.arcs() {
        let ArcInfo::Input { place, reaches, .. } = arc else {
            continue;
        };
        for reach in reaches {
            let names = cells.entry(place).or_default();
            if !names.contains(&reach.place) {
                names.push(reach.place.clone());
            }
        }
    }
    cells
}

/// The name of the cell of the place at `at` among those a place's reaches
/// name: `reach<at>`, or within the cell of a subnet's port at `port`,
/// `port<port>reach<at>`. A name by position, so that no character of a
/// place's name reaches the drawing's syntax.
fn reach_port(port: Option<usize>, at: usize) -> String {
    match port {
        Some(port) => format!("port{port}reach{at}"),
        None => format!("reach{at}"),
    }
}

/// The record fields of the cells for `names`, each its place's name.
fn reach_fields(port: Option<usize>, names: &[String]) -> String {
    names
        .iter()
        .enumerate()
        .map(|(at, name)| format!("<{}> {}", reach_port(port, at), record_text(name)))
        .collect::<Vec<_>>()
        .join("|")
}

/// The attributes of the arrows of one reach entry, `(puts, removes)`,
/// either `None` where the entry draws none. What the transition function
/// puts is an arrow from the transition to the cell, written as an output
/// arc of the same numbers writes them at its head, a name alone as
/// `0..any`, any number; an entry that states a removal alone puts none,
/// and draws no such arrow. What it removes is an arrow from the cell to
/// the transition, its number at its tail where it is not exactly one, as
/// an input arc writes a number: `2`, `0..2`, `1..any`. Neither has a sign.
fn reach_arrows(
    reach: &Reach,
    takes_one: &dyn Fn(&str) -> bool,
    highlight: Option<&str>,
) -> (Option<String>, Option<String>) {
    let line = || vec![String::from("color=black"), String::from("penwidth=1")];
    let puts = match (&reach.count, &reach.removes) {
        (None, Some(_)) => None,
        (count, _) => {
            let any = OutputCount::Range {
                at_least: 0,
                at_most: AtMost::Any,
            };
            let count = count.as_ref().unwrap_or(&any);
            let passes_on = reach.passes_on.as_deref();
            let passes_on_one = passes_on.is_some_and(takes_one);
            let mut attrs = line();
            if let Some(label) = output_label(count, passes_on, passes_on_one) {
                attrs.push(format!("headlabel=\"{}\"", escape(&label)));
            }
            Some(join_attrs(attrs, highlight))
        }
    };
    let removes = reach.removes.map(|removes| {
        let mut attrs = line();
        if removes != Removal::Exactly(1) {
            attrs.push(format!("taillabel=\"{}\"", escape(&removes.to_string())));
        }
        join_attrs(attrs, highlight)
    });
    (puts, removes)
}

/// One transition's node statement, `t<index> [...];`: a box, coloured by
/// its switch, the highlight and whether a firing of it is reserved or in
/// flight.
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
    // A firing reserved waits for someone to launch it: the transition is not
    // working, so its fill alone changes and an outline stays.
    if info.reserved {
        fillcolor = "lightgoldenrod1";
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
        info.batch,
        info.per_thread,
        info.priority,
        info.binding_function,
        info.guard,
        info.placement_function,
        info.reads_external_state,
        info.timing,
        info.net_time_deadline,
        Tries {
            tries: info.tries,
            wait: info.wait_between_tries,
            switched_off: info.switched_off_when_failed,
        },
        info.waits_for_launch.then_some(if info.runs == Runs::None {
            LANDS_ONCE_LAUNCHED
        } else {
            RUNS_ONCE_LAUNCHED
        }),
        info.param_names,
    );
    format!(
        "t{index} [shape=box, style={node_style}, fillcolor={fillcolor}, \
         color={colour}, penwidth={penwidth}, label=\"{}\", tooltip=\"{}\"];",
        escape(&transition_label(&rows)),
        escape(&transition_tooltip(&rows)),
    )
}

/// A place's label: its name, its limits, what it holds over the firings in
/// flight where that is more than its tokens, then one line per token while
/// there is room. The tokens are read once, in one pass: the first ones
/// labelled and the rest only counted, with no list of every token made on
/// the way.
fn place_label(
    source: &impl DotSource,
    style: &Style,
    place: PlaceId,
    info: &PlaceInfo<'_>,
) -> String {
    let mut label = String::from(info.name);
    for line in limit_lines(info)
        .into_iter()
        .chain(criterion_lines(source, place))
    {
        label.push('\n');
        label.push_str(&line);
    }
    if !style.show_tokens {
        return label;
    }
    if info.capacity.is_some()
        && let Some(line) = source.holding(place).and_then(holding_line)
    {
        label.push('\n');
        label.push_str(&line);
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

/// A place's limits as the drawing writes them, each a line of its own,
/// only where declared: `capacity 5`, `keeps 2`.
fn limit_lines(info: &PlaceInfo<'_>) -> Vec<String> {
    let mut lines = Vec::new();
    if let Some(capacity) = info.capacity {
        lines.push(format!("capacity {capacity}"));
    }
    if info.minimum > 0 {
        lines.push(format!("keeps {}", info.minimum));
    }
    lines
}

/// Each completion criterion of the net on `place`, a line of its own, in the order
/// declared.
fn criterion_lines(source: &impl DotSource, place: PlaceId) -> Vec<String> {
    let criteria = source.completion_criteria().iter();
    let here = criteria.filter(|criterion| criterion.place == place);
    here.map(criterion::line).collect()
}

/// What a place holds over the firings in flight, `3 here, 1 out, 1
/// coming`, a part that is 0 left out; `None` with nothing out or coming,
/// when its tokens say it all.
fn holding_line(holding: Holding) -> Option<String> {
    if holding.out == 0 && holding.coming == 0 {
        return None;
    }
    let parts: Vec<String> = [
        (holding.present, "here"),
        (holding.out, "out"),
        (holding.coming, "coming"),
    ]
    .into_iter()
    .filter(|(count, _)| *count > 0)
    .map(|(count, part)| format!("{count} {part}"))
    .collect();
    Some(parts.join(", "))
}

/// A closed subnet place's label, for `shape=Mrecord` (a box with rounded
/// corners): the place's name as the title, then one cell per port, in the
/// subnet's order, with the port's name and, unless the style hides tokens,
/// its count; a quantitative port with its kind and its number alone; and before the count
/// or the number the completion criteria of the net drawn that name it. The
/// cells are named `port0`, `port1`, ... by position, and an
/// arc on a port ends at its cell through that name. Every field is escaped
/// for a record ([`record_text`]), so the result goes between the quotes as
/// it is.
fn subnet_label(
    source: &impl DotSource,
    style: &Style,
    (id, name): (PlaceId, &str),
    ports: &[(PlaceId, PlaceInfo<'_>, &[String])],
) -> String {
    let cells: Vec<String> = ports
        .iter()
        .enumerate()
        .map(|(position, (id, port, reached))| {
            let mut text = port.name.to_owned();
            let lines = match source.quantity(*id) {
                Some(level) => quantity::lines(
                    &level,
                    false,
                    criterion_lines(source, *id),
                    style.show_tokens,
                ),
                None => {
                    let count = style.show_tokens.then(|| port.count.to_string());
                    let declared = limit_lines(port).into_iter();
                    let declared = declared.chain(criterion_lines(source, *id));
                    declared.chain(count).collect()
                }
            };
            for line in lines {
                text.push('\n');
                text.push_str(&line);
            }
            let cell = format!("<port{position}> {}", record_text(&text));
            if reached.is_empty() {
                cell
            } else {
                // A port that holds nets: its cell over the cells of the
                // places of theirs its arcs reach.
                format!("{{{cell}|{{{}}}}}", reach_fields(Some(position), reached))
            }
        })
        .collect();
    // An arc that reads the whole subnet ends at the head, through this name.
    let whole = match read_whole(source).contains(&id) {
        true => "<whole> ",
        false => "",
    };
    let head = format!("{whole}{}", record_text(name));
    if cells.is_empty() {
        format!("{{{head}}}")
    } else {
        format!("{{{head}|{{{}}}}}", cells.join("|"))
    }
}

/// The subnet places whose whole subnet a read arc reads.
fn read_whole(source: &impl DotSource) -> HashSet<PlaceId> {
    let subnets: HashSet<PlaceId> = source
        .places()
        .filter(|(_, info)| info.subnet)
        .map(|(id, _)| id)
        .collect();
    let places = source.arcs().filter_map(|arc| match arc {
        ArcInfo::Input { place, .. } => Some(place),
        _ => None,
    });
    places.filter(|place| subnets.contains(place)).collect()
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

/// What a firing that waits for its launch does.
const RUNS_ONCE_LAUNCHED: &str = "a firing chosen is reserved, its tokens taken, and its \
                                  transition function runs once it is launched";

/// The same of a transition with no transition function.
const LANDS_ONCE_LAUNCHED: &str = "a firing chosen is reserved, its amounts and tokens taken, and \
                                   lands once it is launched";

/// The rows of a transition's box, each with what it is in words, so that
/// its label and its tooltip are built from one list and cannot disagree:
/// its name; its auto-concurrency, `×3`, when it is above 1, as an arc's
/// weight is drawn only above 1; its [batch firing](petritype::TransitionBuilder::batch),
/// `batch`, or with a bound `batch 5..any`, `batch 1..10` or `batch 5..10`;
/// how many calls of its transition function count as one thread against
/// the thread limit, `10 per thread`, when it is not 1; its priority in words,
/// `priority 5` for a number other than 0, the default, which draws
/// nothing, and `priority urgency` for a function named `urgency`; its
/// [binding function](petritype::binding_function), `binding` and its words
/// ([`binding_words`]); its guard in square brackets; `placement route`
/// for a placement function named `route`; `reads external state` when it
/// declares that one of its
/// functions reads what the net does not hold, with `: the clock` when it
/// says what and `, rechecked every 1s` when it says how often
/// ([`Timing::length_words`]); its [timing](petritype::timing) as the
/// timing writes itself, `after 30s`, `every 5min from <anchor>`, `daily at
/// 08:00 +01:00` or a designer's function by its name; its [net-time
/// deadline](petritype::TransitionBuilder::net_time_deadline) as `lands by`
/// and the timing words of its function, `lands by after 5min`; `waits for
/// launch` when its firings are reserved and wait to be launched; and the
/// names of the net parameters its transition function is handed in angle
/// brackets, so that square brackets on a transition mean its guard alone.
/// `waits_for_launch` is what that row says of a transition whose firings wait,
/// [`RUNS_ONCE_LAUNCHED`] or [`LANDS_ONCE_LAUNCHED`].
/// The Python renderer words the rows it has alike
/// (`NodeLabel.transition_rows`). It takes one argument for each thing the
/// box shows, so that a test names each.
#[allow(clippy::too_many_arguments)]
fn transition_rows(
    name: &str,
    auto_concurrency: u32,
    batch: Option<Batch>,
    per_thread: u32,
    priority: &PriorityInfo,
    binding: Option<&BindingFunction>,
    guard: Option<&GuardInfo>,
    placement: Option<&str>,
    external: Option<&ExternalState>,
    timing: Option<&Timing>,
    deadline: Option<&Timing>,
    tries: Tries<'_>,
    waits_for_launch: Option<&str>,
    params: &[String],
) -> Vec<(String, String)> {
    let mut rows = vec![(name.to_owned(), "the transition's name".to_owned())];
    if auto_concurrency > 1 {
        rows.push((
            format!("×{auto_concurrency}"),
            format!(
                "auto-concurrency, up to {auto_concurrency} firings reserved, in flight or between tries at once"
            ),
        ));
    }
    if let Some(batch) = batch {
        let bounds = match (batch.at_least, batch.at_most) {
            (1, None) => String::new(),
            (least, None) => format!(", at least {least}"),
            (1, Some(most)) => format!(", at most {most}"),
            (least, Some(most)) => format!(", from {least} to {most}"),
        };
        rows.push((
            batch.to_string(),
            format!(
                "batch firing: each firing does the transition as many times as fit{bounds}, as \
                 one firing"
            ),
        ));
    }
    if per_thread != 1 {
        rows.push((
            format!("{per_thread} per thread"),
            format!(
                "{per_thread} calls of its transition function count as one thread against the \
                 thread limit, each running on a thread of its own"
            ),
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
    if let Some(binding) = binding {
        rows.push((
            format!("binding {}", binding_words(binding)),
            "binding function, which says what a firing takes from each arc marked chosen"
                .to_owned(),
        ));
    }
    if let Some(guard) = guard {
        rows.push((
            format!("[{}]", guard_label(guard)),
            "guard, which must pass for the transition to be enabled".to_owned(),
        ));
    }
    if let Some(placement) = placement {
        rows.push((
            format!("placement {placement}"),
            "placement function, which says along which output arc each token goes and in what \
             order they land"
                .to_owned(),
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
            row.push_str(&Timing::length_words(interval));
        }
        rows.push((
            row,
            "its guard, a filter, its priority or its binding function reads what the net does \
             not hold, so the net asks again rather than keeping the answer"
                .to_owned(),
        ));
    }
    if let Some(timing) = timing {
        rows.push((
            timing.to_string(),
            "timing: due then, counted from the instant it became enabled, and firable no sooner"
                .to_owned(),
        ));
    }
    if let Some(deadline) = deadline {
        rows.push((
            format!("lands by {deadline}"),
            "net-time deadline: each firing must have landed by then, counted from its launch, \
             or it fails"
                .to_owned(),
        ));
    }
    if tries.tries > 1 {
        let wait = tries
            .wait
            .map_or_else(|| String::from("waits"), Timing::wait_words);
        rows.push((
            format!("tries {}, {wait}", tries.tries),
            format!(
                "tries: a firing's function is started up to {} times, each try after one that \
                 failed or ran out of its real-time limit once the wait is over",
                tries.tries
            ),
        ));
    }
    if tries.switched_off {
        rows.push((
            "switched off when failed".to_owned(),
            "a firing that fails, a cancel excepted, switches the transition off".to_owned(),
        ));
    }
    if let Some(what_then) = waits_for_launch {
        rows.push(("waits for launch".to_owned(), what_then.to_owned()));
    }
    if !params.is_empty() {
        rows.push((
            format!("<{}>", params.join(", ")),
            "parameters the transition function reads".to_owned(),
        ));
    }
    rows
}

/// What a transition's box draws of its tries: how many, its wait between
/// them, and whether its failure switches it off.
#[derive(Clone, Copy)]
struct Tries<'a> {
    tries: u32,
    wait: Option<&'a Timing>,
    switched_off: bool,
}

impl Tries<'_> {
    /// A transition of 1 try, not switched off when it fails: nothing drawn.
    #[cfg(test)]
    const NONE: Tries<'static> = Tries {
        tries: 1,
        wait: None,
        switched_off: false,
    };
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
/// shows and saying what it is, `×3: auto-concurrency, up to 3 firings
/// reserved, in flight or between tries at once`.
fn transition_tooltip(rows: &[(String, String)]) -> String {
    rows.iter()
        .map(|(row, what)| format!("{row}: {what}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The attributes of a place → transition arc, as the definition's
/// drawing has it: no words on the arc; the head says what it does, the
/// line whether its tokens stay and whether it has a filter, the tail how
/// many, under `cancels reserved` for an arc that declares it, `chosen`
/// for one its transition's binding function decides (`chosen`), with a
/// tooltip line saying so, and `nothing in flight inside` for one whose
/// filter, or one it joins, asks for that. `limits` are the words of the limits
/// of an arc of every token ([`limits_words`]).
fn input_attrs(
    kind: ArcKind,
    (filter, cancels_reserved, chosen): (Option<&Filter>, bool, bool),
    limits: Option<&str>,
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
        Does::Take => {}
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
    // The tail: the number of a take or a read arc's list, 1 included, and
    // an inhibitor arc's count above 1; above it, each on a line of its
    // own, `cancels reserved` for an arc that declares it, then `chosen`
    // for one its binding function decides, then `nothing in flight inside`
    // for one whose filter asks for that.
    let number = match kind.count {
        Count::One => None,
        Count::Number(1) if kind.does == Does::Inhibit => None,
        Count::Number(count) => Some(count.to_string()),
        Count::All { at_least, .. } => {
            attrs.push(String::from("dir=both"));
            // A least that is a net parameter is not 0 as declared, whatever
            // it holds.
            let read = limits.is_some_and(|limits| limits.starts_with('<'));
            attrs.push(String::from(if at_least == 0 && !read {
                "arrowtail=obox"
            } else {
                "arrowtail=box"
            }));
            limits.map(str::to_owned)
        }
    };
    let tail: Vec<String> = [
        cancels_reserved.then(|| String::from("cancels reserved")),
        chosen.then(|| String::from("chosen")),
        filter
            .is_some_and(Filter::asks_inside)
            .then(|| String::from("nothing in flight inside")),
        number,
    ]
    .into_iter()
    .flatten()
    .collect();
    if !tail.is_empty() {
        attrs.push(format!("taillabel=\"{}\"", escape(&tail.join("\n"))));
    }
    if chosen {
        attrs.push(format!(
            "tooltip=\"{}\"",
            escape("chosen: the transition's binding function chooses the tokens it takes")
        ));
    }
    join_attrs(attrs, highlight)
}

/// The limits of an arc of every token as its tail writes them: a least above
/// 1 alone, `2`, or with a most both, `0..5` or `2..<load>`, a net parameter
/// in angle brackets; `None` for neither.
fn limits_words(least: &BindingBound, most: Option<&BindingBound>) -> Option<String> {
    match (least, most) {
        (BindingBound::Number(0 | 1), None) => None,
        (least, None) => Some(bound_words(least)),
        (least, Some(most)) => Some(format!("{}..{}", bound_words(least), bound_words(most))),
    }
}

/// A number, or a net parameter in angle brackets.
fn bound_words<N: std::fmt::Display>(bound: &BindingBound<N>) -> String {
    match bound {
        BindingBound::Number(number) => number.to_string(),
        BindingBound::Parameter(name) => format!("<{name}>"),
    }
}

/// A transition's binding function in the words its row writes after
/// `binding`: a designer's by its name, `declaration order`, `even shares`,
/// whatever arcs they name, `parcels as much as fits`, and
/// `heaviest_first cut to limits` for a designer's whose answer is cut.
fn binding_words(binding: &BindingFunction) -> String {
    match binding.info() {
        BindingFunctionInfo::AsMuchAsFits { arc } => format!("{arc} as much as fits"),
        BindingFunctionInfo::DeclarationOrder { .. } => String::from("declaration order"),
        BindingFunctionInfo::EvenShares { .. } => String::from("even shares"),
        BindingFunctionInfo::CutToLimits { cuts } => format!("{cuts} cut to limits"),
        // A designer's, and a binding function this renderer does not know
        // yet, by its name.
        _ => binding.name().to_owned(),
    }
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

/// The attributes of a transition → place arc: at the head, by the place,
/// `passes on <arc>` for an arc that passes on, and under it how many
/// tokens, where that is not the arc's default (one, or for an arc that
/// passes on, as many as its input arc took, which is one where
/// `passes_on_one`, that arc taking exactly one). Which output a transition
/// function's result is given for is the arc's name, which an inspector
/// shows.
fn output_attrs(
    count: &OutputCount,
    passes_on: Option<&str>,
    passes_on_one: bool,
    highlight: Option<&str>,
) -> String {
    let mut attrs = vec![String::from("color=black"), String::from("penwidth=1")];
    if let Some(label) = output_label(count, passes_on, passes_on_one) {
        attrs.push(format!("headlabel=\"{}\"", escape(&label)));
    }
    join_attrs(attrs, highlight)
}

/// The words on an output arc: `passes on <arc>` on a line of its own for
/// an arc that passes on, and the count where it is not the default, in
/// [`OutputCount`]'s words: `3`, `as many as parcels`, `0..1`, `1..any`,
/// `0..as many as parcels`. `None` for an arc of exactly one new token.
/// The default of an arc that passes on is as many as its input arc took,
/// and also exactly one where that arc takes exactly one
/// (`passes_on_one`).
fn output_label(
    count: &OutputCount,
    passes_on: Option<&str>,
    passes_on_one: bool,
) -> Option<String> {
    let default = match passes_on {
        Some(arc) => {
            *count == OutputCount::AsManyAs(arc.to_owned())
                || (passes_on_one && *count == OutputCount::ONE)
        }
        None => *count == OutputCount::ONE,
    };
    let count = (!default).then(|| count.to_string());
    match (passes_on, count) {
        (Some(arc), Some(count)) => Some(format!("passes on {arc}\n{count}")),
        (Some(arc), None) => Some(format!("passes on {arc}")),
        (None, count) => count,
    }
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
/// drawable: a tab becomes four spaces, a carriage return a line break, a
/// carriage return and a line feed one line break, and a NUL is left out.
/// Graphviz draws a tab and a carriage return in ways of its own, and a NUL
/// in its input makes `dot` fail. Only the drawing changes: a name stays as
/// it is in the net and on the wire. The Python renderer makes the same
/// choices.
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
        RUNS_ONCE_LAUNCHED, Tries, caption, drawable, escape, join_attrs, output_attrs,
        output_label, record_text, transition_label, transition_rows, transition_tooltip,
    };
    use petritype::{AtMost, OutputCount, Priority, PriorityInfo, TieBreak};

    /// The label of a transition with no guard and the default priority.
    fn transition_label_of(name: &str, auto_concurrency: u32, params: &[String]) -> String {
        let priority = PriorityInfo::default();
        transition_label(&transition_rows(
            name,
            auto_concurrency,
            None,
            1,
            &priority,
            None,
            None,
            None,
            None,
            None,
            None,
            Tries::NONE,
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
            None,
            1,
            &priority,
            None,
            None,
            None,
            None,
            None,
            None,
            Tries::NONE,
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
            let rows = transition_rows(
                "Cook",
                2,
                None,
                1,
                priority.info(),
                None,
                None,
                None,
                None,
                None,
                None,
                Tries::NONE,
                None,
                &names,
            );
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
            None,
            1,
            Priority::number(2.0).info(),
            None,
            Some(guard.info()),
            None,
            None,
            None,
            None,
            Tries::NONE,
            None,
            &[],
        );
        assert_eq!(transition_label(&rows), "Cook\npriority 2\n[open]");
    }

    /// A placement function is a row by its name, `placement route`, right
    /// after the guard row where there is one and before what is read from
    /// outside, its tooltip line saying what it does; a transition without
    /// one has no such row.
    #[test]
    fn a_placement_function_is_a_row_by_its_name_after_the_guard() {
        let guard = petritype::Guard::function("open", ("order",), |_: &u32| true);
        let external = petritype::ExternalState::new().what("the clock");
        let rows = |guard: Option<&petritype::GuardInfo>, placement: Option<&str>| {
            let rows = transition_rows(
                "Sort",
                1,
                None,
                1,
                Priority::number(0.0).info(),
                None,
                guard,
                placement,
                Some(&external),
                None,
                None,
                Tries::NONE,
                None,
                &[],
            );
            (transition_label(&rows), transition_tooltip(&rows))
        };
        let (label, tooltip) = rows(Some(guard.info()), Some("route"));
        assert_eq!(
            label,
            "Sort\n[open]\nplacement route\nreads external state: the clock"
        );
        assert!(
            tooltip.contains(
                "\nplacement route: placement function, which says along which output arc \
                 each token goes and in what order they land\n"
            ),
            "{tooltip}"
        );
        assert_eq!(
            rows(None, Some("route")).0,
            "Sort\nplacement route\nreads external state: the clock"
        );
        assert_eq!(
            rows(Some(guard.info()), None).0,
            "Sort\n[open]\nreads external state: the clock"
        );
    }

    /// How many calls of a transition's function count for each thread is a
    /// row when it is not 1, after the auto-concurrency and before the
    /// priority, its tooltip line saying what it means.
    #[test]
    fn per_thread_other_than_one_is_a_row_after_the_auto_concurrency() {
        let names = [String::from("rush")];
        let rows = |per_thread: u32| {
            let rows = transition_rows(
                "Fetch",
                20,
                None,
                per_thread,
                Priority::number(5.0).info(),
                None,
                None,
                None,
                None,
                None,
                None,
                Tries::NONE,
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
             ×20: auto-concurrency, up to 20 firings reserved, in flight or between tries at once\n\
             10 per thread: 10 calls of its transition function count as one thread against \
             the thread limit, each running on a thread of its own\n\
             priority 5: holds back transitions of lower priority in this net\n\
             <rush>: parameters the transition function reads"
        );
        let rows = transition_rows(
            "Fetch",
            1,
            None,
            3,
            &PriorityInfo::default(),
            None,
            None,
            None,
            None,
            None,
            None,
            Tries::NONE,
            None,
            &[],
        );
        assert_eq!(transition_label(&rows), "Fetch\n3 per thread");
    }

    /// A transition that declares it reads external state has a row for it,
    /// after its guard and before its parameters: `reads external state`,
    /// with `: <what>` when it says what and `, rechecked every <length>`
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
                None,
                1,
                &PriorityInfo::default(),
                None,
                Some(guard.info()),
                None,
                external,
                None,
                None,
                Tries::NONE,
                None,
                &names,
            );
            (transition_label(&rows), transition_tooltip(&rows))
        };
        let (label, tooltip) = rows(None);
        assert_eq!(label, "Tick\n[daytime]\n<rush>");
        assert!(!tooltip.contains("external"), "{tooltip}");

        let what = "its guard, a filter, its priority or its binding function reads what the \
                    net does not hold, so the net asks again rather than keeping the answer";
        let marked = |external: ExternalState, row: &str| {
            let (label, tooltip) = rows(Some(&external));
            assert_eq!(label, format!("Tick\n[daytime]\n{row}\n<rush>"));
            assert_eq!(
                tooltip,
                format!(
                    "Tick: the transition's name\n\
                     [daytime]: guard, which must pass for the transition to be enabled\n\
                     {row}: {what}\n\
                     <rush>: parameters the transition function reads"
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
            "reads external state, rechecked every 1500ms",
        );
        marked(
            ExternalState::new().recheck_every(Duration::from_secs(300)),
            "reads external state, rechecked every 5min",
        );
    }

    /// A transition of more than 1 try has one row for its tries and its
    /// wait, `at once` for a wait of 0, `waits` and a length, `waits 1s
    /// doubling`, `waits until` and a schedule, `waits` and a designer's
    /// function by its name; and one more, `switched off when failed`,
    /// where declared; both after its net-time deadline and before `waits
    /// for launch`. A transition of 1 try draws no row for it.
    #[test]
    fn tries_are_a_row_and_a_switch_off_another() {
        use petritype::{Parameter, Timing};
        use std::time::{Duration, SystemTime};

        let names = [String::from("rush")];
        let deadline = Timing::after(Duration::from_secs(300));
        let label = |tries: Tries<'_>| {
            transition_label(&transition_rows(
                "Charge",
                1,
                None,
                1,
                &PriorityInfo::default(),
                None,
                None,
                None,
                None,
                None,
                Some(&deadline),
                tries,
                Some(RUNS_ONCE_LAUNCHED),
                &names,
            ))
        };
        assert_eq!(
            label(Tries::NONE),
            "Charge\nlands by after 5min\nwaits for launch\n<rush>"
        );
        let waits = |wait: Timing| {
            label(Tries {
                tries: 3,
                wait: Some(&wait),
                switched_off: false,
            })
        };
        let row =
            |row: &str| format!("Charge\nlands by after 5min\n{row}\nwaits for launch\n<rush>");
        assert_eq!(
            waits(Timing::after(Duration::ZERO)),
            row("tries 3, at once")
        );
        assert_eq!(
            waits(Timing::after(Duration::from_secs(30))),
            row("tries 3, waits 30s")
        );
        assert_eq!(
            waits(Timing::after(Parameter::named("pause"))),
            row("tries 3, waits <pause>")
        );
        assert_eq!(
            waits(Timing::doubling(Duration::from_secs(1))),
            row("tries 3, waits 1s doubling")
        );
        assert_eq!(
            waits(Timing::every(Duration::from_secs(300)).into()),
            row("tries 3, waits until every 5min")
        );
        assert_eq!(
            waits(Timing::daily_at("08:00", "+01:00")),
            row("tries 3, waits until daily at 08:00 +01:00")
        );
        assert_eq!(
            waits(Timing::wait_function(
                "backoff",
                (),
                |start: SystemTime, _: u32| Some(start)
            )),
            row("tries 3, waits backoff")
        );
        let wait = Timing::doubling(Duration::from_secs(1));
        let rows = transition_rows(
            "Charge",
            1,
            None,
            1,
            &PriorityInfo::default(),
            None,
            None,
            None,
            None,
            None,
            None,
            Tries {
                tries: 2,
                wait: Some(&wait),
                switched_off: true,
            },
            None,
            &[],
        );
        assert_eq!(
            transition_label(&rows),
            "Charge\ntries 2, waits 1s doubling\nswitched off when failed"
        );
        assert!(
            transition_tooltip(&rows).contains(
                "switched off when failed: a firing that fails, a cancel excepted, switches the \
                 transition off"
            ),
            "{}",
            transition_tooltip(&rows)
        );
        assert_eq!(
            label(Tries {
                tries: 1,
                wait: None,
                switched_off: true,
            }),
            "Charge\nlands by after 5min\nswitched off when failed\nwaits for launch\n<rush>"
        );
    }

    /// A timed transition has a row for its timing, after the row for
    /// reading external state and before `waits for launch`, written as the
    /// timing writes itself, lengths as a recheck's interval is, and a
    /// tooltip line saying what it means. An untimed one has none.
    #[test]
    fn a_timing_is_a_row_after_reading_external_state() {
        use petritype::{ExternalState, Parameter, Timing};
        use std::time::{Duration, SystemTime};

        let names = [String::from("rush")];
        let external = ExternalState::new().what("the clock");
        let rows = |timing: Option<&Timing>| {
            let rows = transition_rows(
                "Tick",
                1,
                None,
                1,
                &PriorityInfo::default(),
                None,
                None,
                None,
                Some(&external),
                timing,
                None,
                Tries::NONE,
                Some(RUNS_ONCE_LAUNCHED),
                &names,
            );
            (transition_label(&rows), transition_tooltip(&rows))
        };
        let (label, _) = rows(None);
        assert_eq!(
            label,
            "Tick\nreads external state: the clock\nwaits for launch\n<rush>"
        );
        let anchor = SystemTime::UNIX_EPOCH + Duration::from_secs(7);
        let later = |row: &str, timing: Timing| {
            let (label, tooltip) = rows(Some(&timing));
            assert_eq!(
                label,
                format!("Tick\nreads external state: the clock\n{row}\nwaits for launch\n<rush>")
            );
            assert!(
                tooltip.contains(&format!(
                    "\n{row}: timing: due then, counted from the instant it became enabled, and \
                     firable no sooner\nwaits for launch"
                )),
                "{tooltip}"
            );
        };
        later("after 30s", Timing::after(Duration::from_secs(30)));
        later("every 5min", Timing::every(Duration::from_secs(300)).into());
        later(
            "every 1min from 1970-01-01T00:00:07.000Z",
            Timing::every(Duration::from_secs(60)).anchor(anchor).into(),
        );
        later("daily at 08:00 +01:00", Timing::daily_at("08:00", "+01:00"));
        later("after <wait>", Timing::after(Parameter::named("wait")));
        later(
            "later",
            Timing::function("later", (), |start: SystemTime| Some(start)),
        );
    }

    /// A transition with a net-time deadline has a row for it, after the
    /// row for its timing and before `waits for launch`: `lands by` and the
    /// words its timing function writes, with a tooltip line saying what it
    /// means. One without has none.
    #[test]
    fn a_net_time_deadline_is_a_row_after_the_timing() {
        use petritype::Timing;
        use std::time::{Duration, SystemTime};

        let names = [String::from("rush")];
        let timing = Timing::after(Duration::from_secs(30));
        let rows = |deadline: Option<&Timing>| {
            let rows = transition_rows(
                "Glaze",
                1,
                None,
                1,
                &PriorityInfo::default(),
                None,
                None,
                None,
                None,
                Some(&timing),
                deadline,
                Tries::NONE,
                Some(RUNS_ONCE_LAUNCHED),
                &names,
            );
            (transition_label(&rows), transition_tooltip(&rows))
        };
        assert_eq!(rows(None).0, "Glaze\nafter 30s\nwaits for launch\n<rush>");
        let lands = |row: &str, deadline: Timing| {
            let (label, tooltip) = rows(Some(&deadline));
            assert_eq!(
                label,
                format!("Glaze\nafter 30s\n{row}\nwaits for launch\n<rush>")
            );
            assert!(
                tooltip.contains(&format!(
                    "\n{row}: net-time deadline: each firing must have landed by then, counted \
                     from its launch, or it fails\nwaits for launch"
                )),
                "{tooltip}"
            );
        };
        lands(
            "lands by after 5min",
            Timing::after(Duration::from_secs(300)),
        );
        lands(
            "lands by daily at 17:00 +00:00",
            Timing::daily_at("17:00", "+00:00"),
        );
        lands(
            "lands by in time",
            Timing::function("in time", (), |launch: SystemTime| Some(launch)),
        );
    }

    /// A length is drawn in the largest of `d`, `h`, `min`, `s` and `ms` in
    /// which it is a whole number, and one that is no whole number of
    /// milliseconds in milliseconds with their fraction, in the words of the
    /// one writer, `Timing::length_words`: a recheck's interval as a
    /// timing's lengths.
    #[test]
    fn a_length_is_drawn_in_the_largest_unit_it_is_whole_in() {
        use petritype::{ExternalState, Timing};
        use std::time::Duration;
        let cases = [
            (Duration::from_secs(2 * 86_400), "2d"),
            (Duration::from_secs(2 * 3_600), "2h"),
            (Duration::from_secs(25 * 3_600), "25h"),
            (Duration::from_secs(300), "5min"),
            (Duration::from_secs(90), "90s"),
            (Duration::from_secs(1), "1s"),
            (Duration::from_millis(1_500), "1500ms"),
            (Duration::from_millis(250), "250ms"),
            (Duration::from_micros(500), "0.5ms"),
            (Duration::from_micros(1_500), "1.5ms"),
            (Duration::from_nanos(1_000_250), "1.00025ms"),
            (Duration::ZERO, "0s"),
        ];
        for (interval, words) in cases {
            assert_eq!(Timing::length_words(interval), words, "{interval:?}");
            let rows = transition_rows(
                "Look",
                1,
                None,
                1,
                &PriorityInfo::default(),
                None,
                None,
                None,
                Some(&ExternalState::new().recheck_every(interval)),
                Some(&Timing::after(interval)),
                None,
                Tries::NONE,
                None,
                &[],
            );
            assert_eq!(
                transition_label(&rows),
                format!("Look\nreads external state, rechecked every {words}\nafter {words}"),
                "{interval:?}: a recheck's row and a timing's"
            );
        }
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
             ×3: auto-concurrency, up to 3 firings reserved, in flight or between tries at once\n\
             <rush, heat>: parameters the transition function reads",
        );
        assert_eq!(
            tooltip_of("Cook", 2, &[]),
            "Cook: the transition's name\n\
             ×2: auto-concurrency, up to 2 firings reserved, in flight or between tries at once",
        );
        // Each tooltip line starts with its label line.
        let rows = transition_rows(
            "Cook",
            3,
            None,
            1,
            &PriorityInfo::default(),
            None,
            None,
            None,
            None,
            None,
            None,
            Tries::NONE,
            None,
            &names,
        );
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
             ×2: auto-concurrency, up to 2 firings reserved, in flight or between tries at once",
        );
    }

    /// An output arc's words leave out the count it has by default: one
    /// for an arc that does not pass on, as many as its input arc took for
    /// one that does, which is one where that arc takes one. Any other
    /// count is written, on a line of its own under `passes on <arc>`, one
    /// included.
    #[test]
    fn an_output_arc_writes_its_count_where_it_is_not_the_default() {
        let as_many_as = |arc: &str| OutputCount::AsManyAs(arc.to_owned());
        assert_eq!(output_label(&OutputCount::ONE, None, false), None);
        assert_eq!(
            output_label(&OutputCount::Exactly(3), None, false).as_deref(),
            Some("3")
        );
        assert_eq!(
            output_label(&as_many_as("pair"), None, false).as_deref(),
            Some("as many as pair")
        );
        assert_eq!(
            output_label(&as_many_as("pair"), Some("pair"), false).as_deref(),
            Some("passes on pair")
        );
        assert_eq!(
            output_label(&OutputCount::ONE, Some("pair"), false).as_deref(),
            Some("passes on pair\n1"),
            "one is not the default of an arc that passes on more than one"
        );
        assert_eq!(
            output_label(&OutputCount::ONE, Some("parcel"), true).as_deref(),
            Some("passes on parcel"),
            "one is the default of an arc that passes on an arc of one"
        );
        assert_eq!(
            output_label(&OutputCount::Exactly(3), Some("parcel"), true).as_deref(),
            Some("passes on parcel\n3")
        );
        let some = OutputCount::Range {
            at_least: 0,
            at_most: AtMost::AsManyAs(String::from("pair")),
        };
        assert_eq!(
            output_label(&some, Some("pair"), false).as_deref(),
            Some("passes on pair\n0..as many as pair")
        );
        // Escaped as any label is: the line break as `\n`, and a quote and
        // a backslash in an arc's name with a backslash before each.
        assert_eq!(
            output_attrs(&some, Some("pair"), false, None),
            r#"color=black, penwidth=1, headlabel="passes on pair\n0..as many as pair""#
        );
        assert_eq!(
            output_attrs(&OutputCount::ONE, Some(r#"a "b"\c"#), false, Some("red")),
            r#"color=red, penwidth=2, headlabel="passes on a \"b\"\\c\n1""#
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
