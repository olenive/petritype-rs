//! What a net waits for, as one typed answer ([`Waiting`]): what
//! [`Net::waiting`] tells at any time, and a run's
//! [`RunSummary::waiting`](crate::drivers::RunSummary::waiting) as it ends.
//!
//! Each kind is a value of its own, so that a program reads the kind, the
//! instant and the names from fields and never from the sentence,
//! [`words`](Waiting::words), which is for people.

use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind};

use crate::amount_arcs::{AmountHeld, reads_words, waiting_words};
use crate::clock::{Due, DueKind, SystemTime};
use crate::deep::Level;
use crate::error::{PathStep, SelectionFailed, TokenUse, carrier_said, token_use_words};
use crate::event::FailureKind;
use crate::filter::Filter;
use crate::firing::{Held, held_by_switch};
use crate::ids::{FiringId, NetId, PlaceId, TokenId, TransitionId};
use crate::nested::At;
use crate::net::Net;
use crate::net_keys::NetKey;
use crate::quantity_place::AnyAmount;
use crate::search::{ForAKey, held_back_for_a_key, waits_inside};
use crate::summary::InFlight;
use crate::thread_limit::{Call, InUse, ThreadsElsewhere};
use crate::transition::UnderWay;

/// What a net waits for where a run that went on would launch nothing
/// ([`Net::waiting`]), and it is not quiescent: the first of these kinds
/// that holds, in this order, but for the net asked itself held, which goes
/// before them all ([`Held`](Waiting::Held)). Each carries [`words`](Waiting::words), the
/// sentence for people, and every value the sentence names as a field, each
/// net named by its [`path`](Waiting::path) from the net asked down.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Waiting {
    /// A firing reserved whose cancel was not asked, here or in a net
    /// inside, waits for its [launch](Net::launch) from outside.
    Launch(LaunchWaiting),
    /// In a net inside another, with nothing in flight in it or a net inside
    /// it: all that would launch waits for a thread that a firing outside
    /// it has. A [`Clock`](Waiting::Clock) that names what was due by a
    /// run's instant ([`Limits::until`](crate::drivers::Limits::until)), or
    /// what is due in a net a firing holds, goes before it.
    Thread(ThreadWaiting),
    /// The clock: something is due in a net a firing holds, whatever is in
    /// flight, and waits until that firing lets go; or nothing is in flight
    /// in the tree, and something a run wakes for is due later.
    Clock(ClockWaiting),
    /// A firing between tries waits for its transition to be switched on,
    /// with no deadline that comes first.
    Switch(SwitchWaiting),
    /// A transition kept enabled, here or in a net a deep step enters, every
    /// binding of which fits a token in use.
    FreeToken(FreeTokenWaiting),
    /// A net a token carries has something enabled, at any depth, and is
    /// held still by a firing that reads the token, or whose abandoned
    /// function keeps it. Or, asked from the net around, as the runner asks,
    /// the net asked has, or has a firing reserved whose cancel was not asked,
    /// and is itself held: nothing there launches until that firing lets go, a
    /// reservation included, so this is then the first answer. Or, of a run
    /// that ended with none of the above
    /// ([`RunSummary::waiting`](crate::drivers::RunSummary::waiting)), a net a
    /// token carries has a firing in flight that cannot land yet, the token
    /// kept by an abandoned function or by a loan not yet dropped.
    Held(HeldWaiting),
}

/// A firing reserved waits for its launch ([`Waiting::Launch`]): the first
/// reserved whose cancel was not asked, in the order the tree is walked,
/// this net's before those of the nets inside it, each net's in the order
/// reserved.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct LaunchWaiting {
    /// `firing 3 of transition "Approve" waits for a launch`, said where.
    pub words: String,
    /// The firing, in its net.
    pub firing: FiringId,
    /// Its transition, in its net.
    pub transition: TransitionId,
    /// That transition's name.
    pub name: String,
    /// The way down to its net from the net asked, empty for that net.
    pub path: Vec<PathStep>,
    /// What the net waits for on the clock beside the reservation, where
    /// it does, as if nothing were reserved: what a run on a clock that
    /// moves sleeps for, the firing left reserved.
    pub clock: Option<ClockWaiting>,
}

/// All that would launch in a net inside another waits for a thread that a
/// firing outside it, of a net around it or beside it, has
/// ([`Waiting::Thread`]): it launches in a call once that firing has landed,
/// or failed.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ThreadWaiting {
    /// `transition "Ring" waits for a thread: firing 1 of transition "Mix"
    /// of net "house" has one, until it lands`, said where; for a due try,
    /// `the next try of firing 1 of transition "Charge" waits for a thread:
    /// ...`.
    pub words: String,
    /// The transition whose launch waits, in its net: of the tries due, the
    /// one a run launches first, else the first transition, the nets in
    /// walk order and each net's transitions in declaration order.
    pub transition: TransitionId,
    /// That transition's name.
    pub name: String,
    /// The way down to its net from the net asked, empty for that net.
    pub path: Vec<PathStep>,
    /// The firing whose next try it is, in that net, for a due try.
    pub firing: Option<FiringId>,
    /// The firing that has a thread, where several do the first in the order
    /// the tree is walked, a net before the nets inside it, each net's by
    /// firing id, [`InFlight`](HolderState::InFlight). It is in no net that a way
    /// down from the net asked leads to, so that its
    /// [`path`](WaitingHolder::path) is `None` here; `words` name its net.
    pub holder: WaitingHolder,
}

/// The net waits for the clock ([`Waiting::Clock`]): the first thing due
/// later that a run wakes for, or a recheck that comes sooner, and of
/// things due at one instant the one a run does first. Or, before any of
/// those, the first timed transition, try or deadline between tries that
/// has come due in a net a firing holds, and waits until that firing,
/// [`holder`](ClockWaiting::holder), lets go (`rules/time.md` 20).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ClockWaiting {
    /// `waits for the clock: transition "Ring" is due to fire at
    /// 2027-01-15T08:00:10.000Z`, said where; for an instant at or before
    /// the clock's reading, `has been due to fire since ...`, `has been due
    /// to be asked again since ...`, `the next try of ... has been due since
    /// ...` and `reached its net_time_deadline at ...`; and where a firing
    /// holds its net, `..., its net held by firing 1 of transition "Look" of
    /// net "yard", until it lands or is cancelled`, or, for a holder between
    /// tries, `until it lands, fails for good or is cancelled`.
    pub words: String,
    /// The instant, on the tree's clock. At or before the clock's reading
    /// where a run given an instant, on either clock, ended at something
    /// due it could not bring about
    /// ([`RunSummary::waiting`](crate::drivers::RunSummary::waiting)), and
    /// where [`holder`](ClockWaiting::holder) says who holds its net.
    pub at: SystemTime,
    /// What is due then, with the firing for a deadline or a try.
    pub what: DueKind,
    /// The transition it is due of, in its net.
    pub transition: TransitionId,
    /// That transition's name.
    pub name: String,
    /// The way down to its net from the net asked, empty for that net.
    pub path: Vec<PathStep>,
    /// Whether it is the deadline of a firing between tries whose
    /// transition is switched off.
    pub switched_off: bool,
    /// The firing that holds the net it is due in, for what has come due and
    /// waits until that firing lets go: a timed transition or a try in a net
    /// whose token a firing has taken or reads, or an abandoned function
    /// keeps, or in a subnet a firing holds at one of its ports, at any
    /// depth inside; and the deadline of a firing between tries in the
    /// first alone, since at a port it fails its firing at the next call.
    /// Where several hold it, the first to take hold. `None` for anything
    /// else.
    pub holder: Option<WaitingHolder>,
}

/// A firing between tries waits for its transition to be switched on
/// ([`Waiting::Switch`]): the first by id in the first net, in walk order,
/// that has one.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct SwitchWaiting {
    /// `firing 1 of transition "Charge" waits between tries for its
    /// transition to be switched on`, said where.
    pub words: String,
    /// The firing, in its net.
    pub firing: FiringId,
    /// Its transition, in its net.
    pub transition: TransitionId,
    /// That transition's name.
    pub name: String,
    /// The way down to its net from the net asked, empty for that net.
    pub path: Vec<PathStep>,
}

/// An enabled transition waits for a free token ([`Waiting::FreeToken`]):
/// the first token in use of its binding, its arcs in declaration order, or,
/// where none is, the first amount it would take that fits but for what other
/// firings read at its [quantitative place](crate::NetBuilder::quantitative_place);
/// as a named [`fire`](Net::fire) of it is refused
/// ([`NetError::TokensBeingRead`](crate::NetError::TokensBeingRead),
/// [`NetError::CarrierBusy`](crate::NetError::CarrierBusy),
/// [`NetError::AmountBeingRead`](crate::NetError::AmountBeingRead)).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct FreeTokenWaiting {
    /// `transition "Change" waits for a free token: firing 1 of transition
    /// "Look" reads a token it would take, until it lands, and ...`, with
    /// why and when to fire it again, said where.
    pub words: String,
    /// The transition that waits, in its net.
    pub transition: TransitionId,
    /// That transition's name.
    pub name: String,
    /// The way down to its net from the net asked, empty for that net.
    pub path: Vec<PathStep>,
    /// The token in use, at a place of that net; `None` where it waits for an
    /// amount.
    pub token: Option<WaitingToken>,
    /// The amount it would take, where what other firings read there leaves
    /// too little: the holder is then the one that reads the most, the lowest
    /// id of several. Hidden: its type is not settled.
    #[doc(hidden)]
    pub amount: Option<WaitingAmount>,
    /// What the transition would do with it.
    pub token_use: TokenUse,
    /// The firing that holds it, the one launched first where several do,
    /// in [`Net::token_held_by`]'s order, its token's net's own before a
    /// subnet's; `None` for a firing of the net around the net asked, which
    /// reads a token at one of its ports and which a net does not see.
    pub holder: Option<WaitingHolder>,
}

/// A net has something enabled and is held still by a firing
/// ([`Waiting::Held`]), so that nothing launches there until that firing lands
/// or fails, or that function returns. Either a net a token carries, which
/// takes no turn of a deep step meanwhile; or the net asked itself, with
/// something enabled in it or a firing reserved there, which a firing around it
/// holds with a token it is carried by, at any depth, or at a port:
/// [`token`](HeldWaiting::token) is then `None`,
/// [`path`](HeldWaiting::path) empty. [`Net::waiting`] sees no net around the
/// one it is asked of and never says the latter, which the runner tells of a
/// net inside. Or, as a run ends, a net a token carries that has a firing in
/// flight, which lands only once the token is let go.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct HeldWaiting {
    /// `a net of token 4 of place "Shelf" has something enabled and is held
    /// still: firing 3 of transition "Read" reads the token that carries
    /// it, until it lands`, said where; of the net asked itself, `the net has
    /// something enabled and is held by firing 1 of transition "Move" of net
    /// "city", until it lands`, or, with nothing enabled there, `the net has
    /// a firing reserved and is held by ...`. As a run ends, `a net of token 4
    /// of place "Shelf" has a firing in flight and is held still: ...`. For a
    /// loan, `...held still: a loan that firing 3 of transition "Move" was
    /// handed keeps the token that carries it, until it is dropped`.
    pub words: String,
    /// The way down from the net asked to the net the token rests in,
    /// empty for that net, and for the net asked itself held.
    pub path: Vec<PathStep>,
    /// The token there; `None` where the net asked is itself held.
    pub token: Option<WaitingToken>,
    /// The firing that holds it, the first to take hold where several do: one
    /// that reads the token, or whose abandoned function or a loan of it, not
    /// yet dropped, keeps it, and, of the net asked itself, one that has taken
    /// it or has an arc on the port too, its [`path`](WaitingHolder::path)
    /// `None`.
    pub holder: WaitingHolder,
}

/// A token a [`Waiting`] names, at a place of the net its path leads to.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct WaitingToken {
    /// The place, as that net names it: for a port of one of its subnet
    /// places, the place it has for the port, whose tokens carry the
    /// subnet's ids.
    pub place: PlaceId,
    /// The place's name, the port's for such a place.
    pub name: String,
    /// The subnet place whose port the place is, by name; `None` for a
    /// place of the net's own.
    pub subnet: Option<String>,
    /// The token's id there; `None` for the subnet of the subnet place `place`, which a
    /// read arc reads whole ([`ReadArc`](crate::ReadArc#a-whole-subnet)).
    pub id: Option<TokenId>,
}

/// What a transition with no binding waits for along an arc whose filter
/// accepts only a token with
/// [nothing in flight inside](crate::Filter::nothing_in_flight_inside), and
/// has accepted none
/// ([`TransitionStatus::waiting_for_work_inside`](crate::TransitionStatus::waiting_for_work_inside)).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct WorkInside {
    /// The arc, by name.
    pub arc: String,
    /// The first token the filter refused for the work inside it alone.
    pub token: WaitingToken,
    /// The firing in flight in a net that token carries, at any depth, its
    /// [`path`](WaitingHolder::path) the way down from the transition's net.
    pub holder: WaitingHolder,
}

/// Why the filter of an arc refused a token that carries nets for its key
/// `quiescent` or `completed`, or, for an inhibitor arc, counted it for that: a
/// designer's function failed as those nets were judged, so the key is false
/// ([`TransitionStatus::failure_inside`](crate::TransitionStatus::failure_inside)).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct FailureInside {
    /// The key, by its name.
    pub key: &'static str,
    /// The token refused, or counted by an inhibitor arc.
    pub token: WaitingToken,
    /// The way down, from the net of the transition that lacks a binding, to
    /// the net in which the function failed: its first step is the token's.
    pub path: Vec<PathStep>,
    /// The net in which the function failed.
    pub net: NetId,
    /// What of that net could not be judged.
    pub what: crate::Unjudged,
    /// What the function failed with.
    pub error: crate::Panicked,
}

/// The place called `place`, or the port of that name of the subnet place
/// `subnet`, in a message.
pub(crate) fn said_at(place: &str, subnet: Option<&str>) -> String {
    match subnet {
        Some(subnet) => format!("port {place:?} of subnet place {subnet:?}"),
        None => format!("place {place:?}"),
    }
}

impl std::fmt::Display for FailureInside {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (of, there) = match self.token.id {
            Some(id) => {
                let at = said_at(&self.token.name, self.token.subnet.as_deref());
                (format!("token {id} at {at}"), "its net")
            }
            None => (format!("the subnet of {:?}", self.token.name), "it"),
        };
        write!(
            f,
            "key {:?} of {of} is false because {} in {there} could not be judged: {}",
            self.key, self.what, self.error,
        )
    }
}

/// The amount a transition that waits for a read to end would take, at a
/// place of the net its path leads to. Hidden: its name is not settled.
#[doc(hidden)]
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct WaitingAmount {
    /// The quantitative place.
    pub place: PlaceId,
    /// Its name.
    pub name: String,
    /// The subnet place whose port the place is, by name; `None` for a place
    /// of the net's own.
    pub subnet: Option<String>,
    /// How much it would take.
    pub amount: AnyAmount,
}

/// The amount is finite, so it is equal to itself.
impl Eq for WaitingAmount {}

/// The firing that holds a token a [`Waiting`] names, has the thread a
/// [`ThreadWaiting`] waits for, or holds the net something a
/// [`ClockWaiting`] names is due in.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct WaitingHolder {
    /// The firing, in its net.
    pub firing: FiringId,
    /// Its transition, in its net.
    pub transition: TransitionId,
    /// That transition's name.
    pub name: String,
    /// The way down to its net from the net asked, empty for that net;
    /// `None` where no way down leads there, its net being around the net
    /// asked or beside it, as a [`ThreadWaiting`]'s always is. `words` name
    /// its net then.
    pub path: Option<Vec<PathStep>>,
    /// How it holds the token, the thread or the net.
    pub state: HolderState,
    /// Whether the firing's cancel was asked, so that it ends as cancelled;
    /// false for [`Keeps`](HolderState::Keeps), a firing that has ended.
    pub cancel_asked: bool,
}

/// How a firing holds what a [`Waiting`] names it for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum HolderState {
    /// The firing reads it, until it lands.
    Reads,
    /// The firing's function, abandoned, was handed it, until it returns, the
    /// firing over, or between tries and reading it too; or
    /// a [`Loan`](crate::Loan) of it that its async function was handed is not
    /// yet dropped, the firing over.
    Keeps,
    /// The firing is in flight: in a net the token carries, at any depth,
    /// or with the thread waited for; or, holding a net something is due or
    /// enabled in, it has taken the token that carries the net or has an arc on a port
    /// of its subnet.
    InFlight,
    /// The firing is reserved in a net the token carries, at any depth; or,
    /// holding a net something is due or enabled in, as one in flight does.
    Reserved,
    /// The firing is between tries, in a net the token carries or holding a
    /// net as one reserved does: until it lands, fails for good or is
    /// cancelled.
    BetweenTries,
}

impl From<UnderWay> for HolderState {
    fn from(under_way: UnderWay) -> HolderState {
        match under_way {
            UnderWay::InFlight => HolderState::InFlight,
            UnderWay::Reserved => HolderState::Reserved,
            UnderWay::BetweenTries => HolderState::BetweenTries,
        }
    }
}

impl Waiting {
    /// The sentence for people, ending where it is, innermost first: ` (in
    /// the net "cabin" of token 1 of place "Depot")`, ` (in the net of
    /// token 1 of place "Tills")` for a token that is itself a net, or ` (in
    /// the net of the subnet place "Desk")`. A program reads the fields.
    pub fn words(&self) -> &str {
        match self {
            Waiting::Launch(waiting) => &waiting.words,
            Waiting::Thread(waiting) => &waiting.words,
            Waiting::Clock(waiting) => &waiting.words,
            Waiting::Switch(waiting) => &waiting.words,
            Waiting::FreeToken(waiting) => &waiting.words,
            Waiting::Held(waiting) => &waiting.words,
        }
    }

    /// The way down from the net asked to the net the answer is about,
    /// empty for that net: for [`Held`](Waiting::Held), the net the token
    /// rests in.
    pub fn path(&self) -> &[PathStep] {
        match self {
            Waiting::Launch(waiting) => &waiting.path,
            Waiting::Thread(waiting) => &waiting.path,
            Waiting::Clock(waiting) => &waiting.path,
            Waiting::Switch(waiting) => &waiting.path,
            Waiting::FreeToken(waiting) => &waiting.path,
            Waiting::Held(waiting) => &waiting.path,
        }
    }
}

impl fmt::Display for Waiting {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.words())
    }
}

/// Something due at an instant in the net that found it, as a
/// [`ClockWaiting`] tells it, its words not yet said where.
pub(crate) struct DueHere {
    at: SystemTime,
    what: DueKind,
    pub(crate) transition: TransitionId,
    pub(crate) name: String,
    pub(crate) switched_off: bool,
    pub(crate) words: String,
}

/// The firing that holds a token of a net, as
/// [`token_holder`](Net::token_holder) finds it.
pub(crate) struct TokenHolder {
    pub(crate) holder: WaitingHolder,
    /// Why its function was abandoned, for one that keeps the token.
    pub(crate) abandoned: Option<FailureKind>,
    /// Whether a loan its function was handed keeps the token.
    pub(crate) loan: bool,
    /// Whether it is between tries.
    pub(crate) between_tries: bool,
    /// The net it is a firing of, named for its words where that is
    /// another net than the token's: ` of net "Level"`.
    of: String,
}

/// How a net is held as something due in it is judged: by nothing; at a port
/// of a subnet it is, or is inside, where a firing has an arc on one; whole, a firing
/// reading such a subnet; or by
/// the token that carries it, or a net it is inside, which a firing has
/// taken or reads or whose abandoned function keeps it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum HeldAs {
    Free,
    AtPort,
    Whole,
    ByToken,
}

impl HeldAs {
    /// How the net around `inside` holds it.
    pub(crate) fn of(inside: &crate::summary::Inside<'_>) -> HeldAs {
        match inside.step {
            _ if !inside.held && inside.at_rest => HeldAs::Free,
            PathStep::Token { .. } => HeldAs::ByToken,
            PathStep::Subnet { .. } if inside.read_whole => HeldAs::Whole,
            PathStep::Subnet { .. } => HeldAs::AtPort,
        }
    }
}

/// Where a net asked what it waits for is looked at from: the net itself,
/// or a net around it, which sees the firings that hold it, and how those
/// hold it.
#[derive(Clone, Copy)]
pub(crate) struct Seen<'a> {
    from: &'a Net,
    held: HeldAs,
}

/// What a net waits for on the clock, and the net of the firing that holds
/// what is due, where no way down from the net asked leads to it.
pub(crate) struct OnClock {
    pub(crate) clock: ClockWaiting,
    pub(crate) around: Option<NetId>,
}

/// Whether the function of a transition of a net can start now, as far as
/// the thread limit goes.
type CanStart<'a> = &'a dyn Fn(&Net, TransitionId) -> bool;

/// The firing that holds a net, as [`net_holder`](Net::net_holder) finds it:
/// its net; it, its path not yet worked out; and who that is in words, until
/// when it holds the net included.
struct NetHolder {
    net: NetId,
    holder: WaitingHolder,
    who: String,
}

/// Whether something of `kind`, once due in a net `held` so, waits until the
/// firing that holds the net lets go: a timed transition and a try do
/// (`nets-inside-nets.md` 5, 20), and the deadline of a firing between tries
/// or in flight in a net held by its token or in a subnet read whole, where one held at a
/// port fails its firing at the next call. A recheck is made as the net is read.
pub(crate) fn waits_until_let_go(kind: DueKind, held: HeldAs) -> bool {
    match kind {
        DueKind::Fire | DueKind::Try(_) => held != HeldAs::Free,
        DueKind::Deadline(_) => held >= HeldAs::Whole,
        DueKind::Recheck => false,
    }
}

/// A launch a round would make but for its function, which cannot start
/// ([`Net::would_launch_with`]): its transition, with its name, for a due
/// try its firing and the instant it came due, and the way down to its net.
pub(crate) struct KeptBack {
    pub(crate) path: Vec<PathStep>,
    pub(crate) transition: TransitionId,
    name: String,
    pub(crate) due: Option<(SystemTime, FiringId)>,
}

impl KeptBack {
    /// That it waits for the thread that `has` has, in words.
    pub(crate) fn words(&self, has: &Call) -> String {
        let what = match self.due {
            Some((_, firing)) => format!(
                "the next try of {}",
                crate::error::firing_of(firing, &self.name)
            ),
            None => format!("transition {:?}", self.name),
        };
        format!(
            "{what} waits for a thread: {} of net {:?} has one, until it lands",
            crate::error::firing_of(has.firing, &has.name),
            has.net,
        )
    }
}

impl Net {
    /// What this net waits for, at any time ([`Waiting`]): `None` where a
    /// run that went on would launch something, as a run reads it before it
    /// ends (`rules/time.md` 20, 21): in this net or a net a deep step
    /// enters, a net held still counted free where the next step of the net
    /// around would let it go, or a try due in any net of the tree that no
    /// firing holds still, a driven place's included, unless all of it waits
    /// for a thread as below; where a choice
    /// there cannot be made, which a step meets rather than waits for; and
    /// where the net is quiescent at every depth. Else the first kind that
    /// holds, in this order:
    ///
    /// - a firing reserved, here or in a net inside, waits for its
    ///   [launch](Net::launch) ([`LaunchWaiting`]), with what the net waits
    ///   for on the clock beside it;
    /// - what is due in a net a firing holds, taken or read with its token
    ///   or held at a port of its subnet, or that its abandoned function
    ///   keeps ([`ClockWaiting`], its [`holder`](ClockWaiting::holder) that
    ///   firing), whatever is in flight: a timed transition, a try or, but
    ///   at a port, the deadline of a firing between tries, or in flight
    ///   unless its function returned in time, which waits until
    ///   that firing lets go. A firing of a net around this one that holds
    ///   it is not seen from here: ask the net around;
    /// - in a net inside another, all that would launch, a due try among it,
    ///   waits for a thread that a firing outside it, in a net around it, has
    ///   ([`ThreadWaiting`]), nothing being in flight in it or a net inside
    ///   it, and no function the engine abandoned keeping all of it from
    ///   launching;
    /// - the clock ([`ClockWaiting`]): nothing is in flight and something a
    ///   run wakes for is due later, a [timed](crate::timing) transition
    ///   here or in a net a deep step enters, enabled and not yet due, or
    ///   the next try or the net-time deadline of a firing between tries
    ///   here or in any net at rest inside that no firing holds still, a
    ///   driven place's included; or, where it comes sooner, the recheck
    ///   of a transition that reads external state, here or in a net a step
    ///   enters. Of things due at one instant, the one a run comes to first:
    ///   its round fails the firings past their deadline, then launches the
    ///   tries due, net by net, this net first and then each net inside in
    ///   walk order, each net's firings by id; then its choice fires a timed
    ///   transition, the nets in the order of their
    ///   [turns](crate::Nested#turns), and of one net's own, of the
    ///   highest priority, the one its [tie-break](crate::TieBreak) takes.
    ///   On a clock that moves a run sleeps until that instant;
    /// - a firing between tries whose transition is switched off, here or
    ///   in such a net inside ([`SwitchWaiting`]);
    /// - a transition enabled whose every binding fits a token in use, here
    ///   or else in a net a deep step enters, as a named `fire` of it is
    ///   refused ([`FreeTokenWaiting`]);
    /// - a net in a token a firing of its net holds, or a loan not yet dropped
    ///   keeps, which takes no turn while it is held, has something enabled
    ///   ([`HeldWaiting`]). That a
    ///   firing of a net around this one holds this one is not seen from here.
    ///
    /// It is one piece of work: what reads external state, here and inside,
    /// is asked again, once.
    ///
    /// ```
    /// use std::sync::{Arc, Barrier};
    ///
    /// use petritype::{HolderState, Lent, NetBuilder, ReadArc, TakeArc, TokenUse, Waiting};
    ///
    /// // Look's transition function waits at a gate, so that its firing stays
    /// // in flight.
    /// let gate = Arc::new(Barrier::new(2));
    /// let held = Arc::clone(&gate);
    /// let mut b = NetBuilder::new();
    /// let light = b.place::<u32>("Light");
    /// let looks = b.place::<()>("Looks");
    /// b.seed(light, [1]);
    /// b.seed(looks, [()]);
    /// let look = b
    ///     .transition("Look", (TakeArc::new(looks).named("look"), ReadArc::new(light).named("light")), (), move |_: Lent<()>, _: &u32| {
    ///         held.wait();
    ///     })
    ///     .id();
    /// let change = b.transition("Change", (TakeArc::new(light).named("light"),), (), |_: Lent<u32>| {}).id();
    /// let mut net = b.build()?;
    ///
    /// let reading = net.fire(look)?.expect("named");
    /// assert_eq!(net.enabled(), [change], "the light is in its place");
    /// assert_eq!(net.fire(None)?, None, "and Change cannot launch");
    /// let Some(Waiting::FreeToken(free)) = net.waiting() else { panic!("Change waits") };
    /// assert_eq!((free.transition, free.token_use), (change, TokenUse::Take));
    /// let holder = free.holder.expect("Look holds the light");
    /// assert_eq!((holder.transition, holder.state), (look, HolderState::Reads));
    ///
    /// gate.wait();
    /// net.wait(&[reading])?;
    /// assert_eq!(net.waiting(), None, "Change can launch");
    /// assert_eq!(net.fire(None)?.map(|firing| firing.transition()), Some(change));
    /// assert_eq!(net.waiting(), None, "nothing is enabled");
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn waiting(&self) -> Option<Waiting> {
        self.waiting_seen(self.seen()).map(|(waiting, _)| waiting)
    }

    /// What `asked`, this net or a net inside it at any depth, taken by a
    /// firing or not, waits for, as [`waiting`](Net::waiting) of it says,
    /// but that a firing of a net around it, up to this one, that holds it
    /// is seen: what is due there and waits until that firing lets go is
    /// then the clock's answer, with that firing as its
    /// [`holder`](ClockWaiting::holder); but where something is enabled there, or
    /// a firing reserved there or below whose cancel was not asked, the first
    /// answer of all is that the net is itself held
    /// ([`HeldWaiting`] with no token), by that firing. Such a holder's
    /// [`path`](WaitingHolder::path) is `None`, no way down from `asked`
    /// leading to its net, whose id comes beside the answer.
    ///
    /// Hidden: for the runner crate, which tells what each net of a tree
    /// waits for.
    #[doc(hidden)]
    pub fn waiting_inside(&self, asked: &Net) -> Option<(Waiting, Option<NetId>)> {
        let mut seen = asked.seen();
        if self.id != asked.id
            && self.holds_anything()
            && let Some(way) = self.find_way_in_hold(asked.id)
        {
            let path: Vec<PathStep> = way.into_iter().map(|level| level.step).collect();
            seen = Seen {
                from: self,
                held: self.held_along(HeldAs::Free, &path),
            };
        }
        asked.waiting_seen(seen)
    }

    /// This net asked, looked at from itself.
    pub(crate) fn seen(&self) -> Seen<'_> {
        Seen {
            from: self,
            held: HeldAs::Free,
        }
    }

    /// [`waiting`](Net::waiting), this net looked at from `seen`, with the
    /// net of a holder no way down from this one leads to. A net itself held
    /// launches nothing, so that what would launch there were it let go is no
    /// reason to answer nothing: that firing is its answer, or else what is
    /// due in it.
    fn waiting_seen(&self, seen: Seen<'_>) -> Option<(Waiting, Option<NetId>)> {
        let _work = self.begin_need();
        if seen.held == HeldAs::Free || self.due_and_held(seen).is_none() {
            let held = seen.from.net_holder(self.id, seen.held, None).is_some();
            match self.would_launch() {
                Err(_) => return None,
                Ok(true) if !held && self.thread_waiting().is_none() => return None,
                Ok(_) => {}
            }
        }
        self.first_waiting(None, seen)
    }

    /// What a run that has come to rest says it waits for
    /// ([`RunSummary::waiting`](crate::drivers::RunSummary::waiting)):
    /// [`waiting`](Net::waiting), unless the run was given `until`
    /// ([`Limits::until`](crate::drivers::Limits::until)) and something is
    /// due at or before the clock's reading that the run could not bring
    /// about ([`next_due`](Net::next_due)): a timed transition outranked,
    /// waiting for a free token or in a net no step enters, or a try that
    /// waits. The clock then names that, at or before the reading, beside a
    /// reservation where one is, on either clock: a run that moves comes to
    /// rest at `until` alone, and one that stands still at `until` or short
    /// of it.
    ///
    /// Hidden: for the runner crate, whose started net says it once at rest.
    #[doc(hidden)]
    pub fn waiting_at_rest(&self, until: Option<SystemTime>) -> Option<Waiting> {
        let _work = self.begin_need();
        let now = self.now();
        let stuck = until
            .and_then(|_| self.first_due())
            .filter(|due| due.at <= now);
        match stuck {
            Some(due) => self.waiting_for_what_is_due(due),
            None => self.waiting(),
        }
    }

    /// What this net waits for, a run of it having ended at `due`, by now, which
    /// it could not bring about ([`waiting_at_rest`](Net::waiting_at_rest)).
    pub(crate) fn waiting_for_what_is_due(&self, due: Due) -> Option<Waiting> {
        let stuck = self.due_waiting(due, self.seen());
        self.first_waiting(stuck, self.seen())
            .map(|(waiting, _)| waiting)
    }

    /// Whether a run on this net that went on would launch, or reserve,
    /// something more: what a run that has come to the instant it was
    /// given reads as it ends (`time.md` 21), in its round's piece of work,
    /// asking nothing its round asked again, and what decides whether a net
    /// waits for anything (`time.md` 20, [`waiting`](Net::waiting)). It
    /// counts:
    ///
    /// - what the choice of this net, or of a net its deep step enters,
    ///   would offer, priority and the order timed transitions came due
    ///   counted, a timed transition due by the clock's reading included;
    /// - a net held still for a firable transition that waits, as the next
    ///   step of the net around would hold it (`nets-inside-nets.md` 21): a
    ///   hold that step ends counts as ended, though a turn before it would
    ///   still find it;
    /// - a try due by the clock's reading in any net of the tree, a driven
    ///   place's included, but where its net is held still, its wait failed
    ///   or its deadline has passed.
    ///
    /// The thread limit and a function abandoned in the tree, which refuse
    /// a launch where it is tried, are not asked: a run that ends
    /// says of both beside this one.
    ///
    /// # Errors
    ///
    /// A choice that cannot be made in a net the step enters, a priority
    /// that is not a finite number or a timing that failed, as the next step
    /// would meet it, with the way down to its net. A guard, filter or
    /// priority that panics panics here, as the step would.
    ///
    /// Hidden: for the runner crate, whose started net reads it where a
    /// turn fired nothing, to take a turn more as a run takes a round more.
    #[doc(hidden)]
    pub fn would_launch(&self) -> Result<bool, SelectionFailed> {
        self.would_launch_with(&|_, _| true, &mut Vec::new(), false)
    }

    /// [`would_launch`](Net::would_launch), of the launches whose function
    /// `can_start`, asked of each net and its transition: one that cannot is
    /// not offered, and waits, firable still, as in a step. Each that waits
    /// so is added to `kept_back`, in the order a run comes to them, as far
    /// as it looked: all of them where the answer is no, or with `every`.
    fn would_launch_with(
        &self,
        can_start: CanStart<'_>,
        kept_back: &mut Vec<KeptBack>,
        every: bool,
    ) -> Result<bool, SelectionFailed> {
        let _work = self.begin_need();
        let above = self.held_from_around();
        let mut holds = Vec::new();
        let mut way = Vec::new();
        let found = (&mut holds, &mut *kept_back);
        let offers = self.offers_down(can_start, &above, &mut way, found, every)?;
        if offers && !every {
            return Ok(true);
        }
        let held = self.refuse_while_held().is_err();
        let found = (&mut way, kept_back);
        Ok(self.try_due_within(can_start, held, &above, &holds, found, every) || offers)
    }

    /// Whether a call that lands would launch a try due by the clock's
    /// reading, in this net or in a net inside it, a driven place's
    /// included: its transition switched on, its net held still by nothing,
    /// no function abandoned in the tree running, and its function within
    /// the thread limit.
    ///
    /// Hidden: for the runner crate, which wakes for one that a request's
    /// own firing had held back.
    #[doc(hidden)]
    pub fn a_due_try_would_launch(&self) -> bool {
        if self.summary().between_tries == 0 || self.refuse_while_abandoned().is_err() {
            return false;
        }
        let limit = self.thread_limit(self.limit_in_force());
        let fits = |net: &Net, transition: TransitionId| {
            let slot = &net.transitions[transition.0 as usize];
            !slot.needs_thread() || limit.fits(slot.share())
        };
        let held = self.refuse_while_held().is_err();
        let above = self.held_from_around();
        let found = (&mut Vec::new(), &mut Vec::new());
        self.try_due_within(&fits, held, &above, &[], found, false)
    }

    /// Whether a call that lands would fail a firing between tries, its
    /// net-time deadline read by the clock or passed, or its wait failed as
    /// a parameter was set, its transition switched on or off, in this net or
    /// in a net inside it, whatever holds that still but a firing, or its
    /// abandoned function, that has the token it is carried by: there it
    /// waits until that lets go (`nets-inside-nets.md` 20).
    ///
    /// Hidden: for the runner crate, which wakes for one that a request's
    /// own firing had held back, or whose wait a request made fail.
    #[doc(hidden)]
    pub fn a_firing_between_tries_would_fail(&self) -> bool {
        if self.summary().between_tries == 0 {
            return false;
        }
        let mut found =
            !self.deadlines_passed_by(self.now()).is_empty() || self.has_a_failed_wait();
        self.each_inside(&mut |inside| {
            if !found && inside.at_rest && !inside.is_had() {
                found = inside.net.a_firing_between_tries_would_fail();
            }
        });
        found
    }

    /// Whether a round more of a run on this net would launch something
    /// beside the calls on threads of firings outside it, in a net around
    /// it: no call on this net or a net inside it lands such a firing, one
    /// whose function has returned included, so its thread stays in use.
    /// This net's own calls are not counted, since the round lands what has
    /// returned first. As [`would_launch`](Net::would_launch) where no
    /// firing outside has a thread, as for the outermost net of a tree.
    fn would_launch_beside_others(
        &self,
        kept_back: &mut Vec<KeptBack>,
    ) -> Result<bool, SelectionFailed> {
        let Some(others) = self.threads_elsewhere() else {
            return self.would_launch();
        };
        let fits = |net: &Net, transition: TransitionId| net.fits_beside(&others, transition);
        self.would_launch_with(&fits, kept_back, false)
    }

    /// The launch that waits for a thread, of a net inside another with
    /// nothing in flight in it or a net inside it, where every launch a round
    /// more would make waits for one that a firing outside it has
    /// ([`would_launch_beside_others`](Net::would_launch_beside_others)): of
    /// the tries due, the one that launches first, else the first
    /// transition. `None` where one would launch, where none is kept back,
    /// and where an abandoned function has a thread or runs in the tree,
    /// which keeps every one back whatever thread is free (`firing.md` 19).
    fn thread_waiting(&self) -> Option<ThreadWaiting> {
        if self.clock.is_outermost()
            || self.summary().flights > 0
            || !self.abandoned_everywhere().is_empty()
        {
            return None;
        }
        let has = self.clock.shared().first_call()?;
        let mut kept_back = Vec::new();
        if self.would_launch_beside_others(&mut kept_back).ok()? {
            return None;
        }
        // The first in walk order of those due together, each net's by id.
        let first_try = kept_back
            .iter()
            .enumerate()
            .filter_map(|(at, each)| Some((each.due?.0, at)))
            .min();
        if kept_back.is_empty() {
            return None;
        }
        let kept = kept_back.swap_remove(first_try.map_or(0, |(_, at)| at));
        Some(ThreadWaiting {
            words: format!("{}{}", kept.words(&has), self.where_said(&kept.path)),
            transition: kept.transition,
            name: kept.name,
            path: kept.path,
            firing: kept.due.map(|(_, firing)| firing),
            holder: has.holder(),
        })
    }

    /// Every launch of a round more that waits for a thread that a firing
    /// outside this net has ([`thread_waiting`](Net::thread_waiting)), whether
    /// or not another would launch, and that firing's call. `None` where none
    /// waits so, and where a choice cannot be made.
    pub(crate) fn kept_back_for_a_thread(&self) -> Option<(Vec<KeptBack>, Call)> {
        if self.clock.is_outermost()
            || self.summary().flights > 0
            || !self.abandoned_everywhere().is_empty()
        {
            return None;
        }
        let has = self.clock.shared().first_call()?;
        let others = self.threads_elsewhere()?;
        let fits = |net: &Net, transition: TransitionId| net.fits_beside(&others, transition);
        let mut kept_back = Vec::new();
        self.would_launch_with(&fits, &mut kept_back, true).ok()?;
        (!kept_back.is_empty()).then_some((kept_back, has))
    }

    /// Whether the function of `transition` of this net can start beside the
    /// calls on threads that `others` counts.
    fn fits_beside(&self, others: &ThreadsElsewhere, transition: TransitionId) -> bool {
        let slot = &self.transitions[transition.0 as usize];
        self.needs_no_seat(transition) || !slot.needs_thread() || others.fits(slot.share())
    }

    /// Whether something would launch in this net, a net inside another, or a
    /// net inside it, as a run on it that waits for nothing ends at rest: a
    /// thread that a firing outside it had has been given back since the run's
    /// round looked, and the run goes on (`firing.md` 36).
    pub(crate) fn may_launch_beside_others(&self) -> bool {
        !self.clock.is_outermost()
            && matches!(self.would_launch_beside_others(&mut Vec::new()), Ok(true))
    }

    /// The tree's thread limit beside the calls on threads this net and the
    /// nets inside it do not count: those of firings, and of functions
    /// abandoned, in a net around it. `None` where there is none.
    fn threads_elsewhere(&self) -> Option<ThreadsElsewhere> {
        if self.clock.is_outermost() {
            return None;
        }
        let own = self.in_use_deep();
        let in_use: InUse = self
            .threads_in_use()
            .into_iter()
            .map(|(share, calls)| {
                (
                    share,
                    calls - own.get(&share).copied().unwrap_or(0).min(calls),
                )
            })
            .filter(|&(_, calls)| calls > 0)
            .collect();
        (!in_use.is_empty()).then(|| ThreadsElsewhere {
            limit: self.threads(),
            in_use,
            // A share of this net's own given back lets a thread be asked
            // for again.
            refused: self.thread_refused() && own.is_empty(),
        })
    }

    /// The first thing due at or before `until`, a run's instant, that has
    /// not launched ([`first_due_of`](Net::first_due_of)), whether or not a
    /// round more would launch it: `None` where nothing is. Where one would
    /// launch something, `launches`, no recheck, which that round would
    /// make.
    fn left_due_by(&self, until: SystemTime, launches: bool) -> Option<Due> {
        self.first_due_of(false, !launches)
            .filter(|due| due.at <= until)
    }

    /// The same as the nets last noted it, a round more launching something:
    /// it asks no function.
    fn left_as_noted(&self, until: SystemTime) -> Option<Due> {
        let flying = |due: &Due| {
            let net = due
                .path
                .iter()
                .try_fold(self, |net, step| net.step_into(step));
            let flight = |firing| net?.transitions[due.transition.0 as usize].flight(firing);
            matches!(due.kind, DueKind::Deadline(firing)
                if !flight(firing).is_some_and(crate::transition::Flight::is_between_tries))
        };
        self.every_due_noted(&|at| at <= until)
            .into_iter()
            .find(|due| due.kind != DueKind::Recheck && !flying(due))
    }

    /// How a run given an instant to go `until`, on a clock that moves, ends
    /// there (`time.md` 21), nothing of it in flight: whether a round more is
    /// taken to launch something, whether this net quiesced, and what it waits
    /// for. The first thing due by the instant
    /// that did not launch, whether or not a round more would launch it;
    /// with none, nothing where its limit on launches is spent, `capped`, or
    /// a round more would launch something once nothing holds it up
    /// ([`would_launch`](Net::would_launch)), not quiesced then, unless it all
    /// waits for a thread of a net around; and else as
    /// [`waiting`](Net::waiting) says.
    ///
    /// # Errors
    ///
    /// As [`would_launch`](Net::would_launch)'s, its panics among them.
    pub(crate) fn left_at(
        &self,
        until: SystemTime,
        capped: bool,
    ) -> Result<(bool, bool, Option<Waiting>), SelectionFailed> {
        let _work = self.begin_need();
        let more = capped || self.would_launch()?;
        let left = match capped {
            true => self.left_as_noted(until),
            false => self.left_due_by(until, more),
        };
        if more && left.is_none() && (capped || self.thread_waiting().is_none()) {
            return Ok((more, false, None));
        }
        let left = left.and_then(|due| self.due_waiting(due, self.seen()));
        let waiting = self
            .first_waiting(left, self.seen())
            .map(|(waiting, _)| waiting);
        let (rests, waiting) = self.ended(waiting);
        Ok((more, rests, waiting))
    }

    /// How a run ends that would launch nothing more, `waiting` what this net
    /// then waits for: whether it is at rest, and what it waits for. With a
    /// firing in flight still in a net inside, it is not (`firing.md` 4), and
    /// waits, where for nothing else, for what keeps that firing from landing
    /// ([`held_in_flight`](Net::held_in_flight)).
    pub(crate) fn ended(&self, waiting: Option<Waiting>) -> (bool, Option<Waiting>) {
        if self.summary().flights == 0 {
            return (waiting.is_none(), waiting);
        }
        let held = || self.held_in_flight(None, self, &mut Vec::new());
        (false, waiting.or_else(|| held().map(Waiting::Held)))
    }

    /// What a net whose run ends now, at its instant `until` on a clock that
    /// moves, waits for where it leaves something due by then: the clock,
    /// for the first such thing, beside a reservation where one is, as the
    /// library's run says it ([`left_at`](Net::left_at)). `None` where it leaves
    /// nothing so. It is
    /// read in the piece of work
    /// under way, or else on the answers of the one numbered `since`
    /// ([`last_piece_of_work`](Net::last_piece_of_work)) and those after
    /// it, asking again nothing they asked: the last turn's.
    ///
    /// # Errors
    ///
    /// As [`would_launch`](Net::would_launch)'s, its panics among them.
    ///
    /// Hidden: for the runner crate, whose started net stops there.
    #[doc(hidden)]
    pub fn waiting_left_due(
        &self,
        until: SystemTime,
        since: u64,
    ) -> Result<Option<Waiting>, SelectionFailed> {
        let _work = crate::clock::Work::resume(&self.clock, since);
        let more = self.would_launch()? || self.summary().flights > 0;
        let left = self.left_due_by(until, more);
        Ok(left
            .and_then(|due| self.due_waiting(due, self.seen()))
            .and_then(|clock| self.first_waiting(Some(clock), self.seen()))
            .map(|(waiting, _)| waiting))
    }

    /// Whether the choice of this net, at `way` from the net a run runs, or
    /// of a net its deep step enters that nothing holds still, would offer
    /// something now whose function `can_start`, `above` the nets the nets
    /// around it hold still. Each
    /// net found to offer nothing is noted in `holds`, with what its next
    /// step would hold still. With `every`, it looks in each net though
    /// something is offered.
    fn offers_down(
        &self,
        can_start: CanStart<'_>,
        above: &[NetId],
        way: &mut Vec<Level>,
        (holds, kept_back): (&mut Vec<(NetId, Vec<NetId>)>, &mut Vec<KeptBack>),
        every: bool,
    ) -> Result<bool, SelectionFailed> {
        let offered = match self.uniform_priority() {
            Some(_) => self.launchable(),
            None => self.ranking().map_err(|failed| failed.along(way))?.offer(),
        };
        let mut offers = Vec::new();
        for transition in offered {
            if !can_start(self, transition) {
                kept_back.push(self.kept_back(way, transition, None));
            } else if every {
                offers.push(transition);
            } else {
                return Ok(true);
            }
        }
        let next = self.held_next(&offers);
        let mut above = above.to_vec();
        above.extend(&next);
        holds.push((self.id, next));
        let mut found = Ok(!offers.is_empty());
        self.each_inside(&mut |inside| {
            if found.is_err()
                || !every && matches!(found, Ok(true))
                || !inside.stepped
                || inside.held
                || above.contains(&inside.net.id)
            {
                return;
            }
            way.push(Level {
                step: inside.step,
                id: inside.net.id,
            });
            let inner = (&mut *holds, &mut *kept_back);
            let inner = inside.net.offers_down(can_start, &above, way, inner, every);
            found = inner.map(|inner| inner || matches!(found, Ok(true)));
            way.pop();
        });
        found
    }

    /// The nets this net's next choice would hold still, it offering
    /// `offered`: what [`update_holds`](Net::update_holds) would set then.
    fn held_next(&self, offered: &[TransitionId]) -> Vec<NetId> {
        self.holds_now(offered)
            .ok()
            .flatten()
            .unwrap_or_default()
            .into_iter()
            .map(|(_, held)| held)
            .collect()
    }

    /// Whether a try whose function `can_start` is due by the clock's
    /// reading in this net, unless `held` says it is held still, or in a net inside it, at any depth,
    /// a driven one included, that nothing holds still: a net at
    /// rest, not read by a firing nor reached at a port, and held by no
    /// net around, `above` those the nets around this one hold. Each net
    /// noted in `holds` holds what its next step would hold; any other what
    /// it holds now.
    fn try_due_within(
        &self,
        can_start: CanStart<'_>,
        held: bool,
        above: &[NetId],
        holds: &[(NetId, Vec<NetId>)],
        (way, kept_back): (&mut Vec<Level>, &mut Vec<KeptBack>),
        every: bool,
    ) -> bool {
        if held || self.summary().between_tries == 0 {
            return false;
        }
        let mut found = false;
        for (at, firing, transition) in self.tries_that_would_launch() {
            if !can_start(self, transition) {
                kept_back.push(self.kept_back(way, transition, Some((at, firing))));
            } else if every {
                found = true;
            } else {
                return true;
            }
        }
        let mut above = above.to_vec();
        match holds.iter().find(|(id, _)| *id == self.id) {
            Some((_, next)) => above.extend(next),
            None => above.extend(self.holds.iter().map(|&(_, held)| held)),
        }
        self.each_inside(&mut |inside| {
            if found && !every {
                return;
            }
            let still = !inside.at_rest || inside.held || above.contains(&inside.net.id);
            way.push(Level {
                step: inside.step,
                id: inside.net.id,
            });
            let inner = (&mut *way, &mut *kept_back);
            found |= (inside.net).try_due_within(can_start, still, &above, holds, inner, every);
            way.pop();
        });
        found
    }

    /// The launch of `transition` of this net, at `way` from the net asked,
    /// its next try `due` where it is one.
    fn kept_back(
        &self,
        way: &[Level],
        transition: TransitionId,
        due: Option<(SystemTime, FiringId)>,
    ) -> KeptBack {
        KeptBack {
            path: way.iter().map(|level| level.step.clone()).collect(),
            transition: TransitionId::of(self.family(), transition.0 as usize),
            name: self.transitions[transition.0 as usize].name.clone(),
            due,
        }
    }

    /// The first kind of [`Waiting`] that holds, nothing able to launch but
    /// for a thread a firing outside has: the firing that holds this net,
    /// where something is enabled in it or a firing reserved there waits for
    /// its launch, since neither launches until that lets go; else the kinds in their order;
    /// `stuck`, where given, what the net waits for on the clock, and else
    /// what is due in a net a firing holds, `seen` where this net is looked
    /// at from ([`due_and_held`](Net::due_and_held)). With the net of a
    /// holder no way down from this one leads to.
    pub(crate) fn first_waiting(
        &self,
        stuck: Option<OnClock>,
        seen: Seen<'_>,
    ) -> Option<(Waiting, Option<NetId>)> {
        if let Some((held, whose)) = self.held_itself(seen) {
            return Some((Waiting::Held(held), Some(whose)));
        }
        let stuck = stuck.or_else(|| self.due_waiting(self.due_and_held(seen)?, seen));
        let left_due = stuck.is_some();
        let (clock, around) = match stuck {
            Some(OnClock { clock, around }) => (Some(clock), around),
            None => (self.clock_waiting(), None),
        };
        self.first_beside(clock, left_due)
            .map(|waiting| (waiting, around))
    }

    /// [`first_waiting`](Net::first_waiting), the net waiting for `clock` on
    /// the clock, for something due already where `left_due`: the one place
    /// that keeps the order of the kinds beside the firing that holds this
    /// net itself (`time.md` 20).
    fn first_beside(&self, clock: Option<ClockWaiting>, left_due: bool) -> Option<Waiting> {
        if let Some((path, (firing, transition, name))) = self.first_reserved() {
            return Some(Waiting::Launch(LaunchWaiting {
                words: format!(
                    "{} waits for a launch{}",
                    crate::error::firing_of(firing, &name),
                    self.where_said(&path)
                ),
                firing,
                transition,
                name,
                path,
                clock,
            }));
        }
        if !left_due && let Some(thread) = self.thread_waiting() {
            return Some(Waiting::Thread(thread));
        }
        if let Some(clock) = clock {
            return Some(Waiting::Clock(clock));
        }
        if let Some(switch) = self.switch_waiting() {
            return Some(Waiting::Switch(switch));
        }
        if let Some(free) = self.tokens_within(self, &mut Vec::new()) {
            return Some(Waiting::FreeToken(free));
        }
        self.held_within(None, self, &mut Vec::new())
            .map(Waiting::Held)
    }

    /// This net held, looked at from `seen`, by a firing around it, with
    /// something enabled in it ([`enabled_deep`](Net::enabled_deep)), or a
    /// firing reserved that waits for its launch
    /// ([`first_reserved`](Net::first_reserved)): the firing that holds it,
    /// and the net that is of. `None` where none is seen to hold it.
    fn held_itself(&self, seen: Seen<'_>) -> Option<(HeldWaiting, NetId)> {
        let NetHolder { net, holder, who } = seen.from.net_holder(self.id, seen.held, None)?;
        let has = if self.enabled_deep() {
            "something enabled"
        } else if self.first_reserved().is_some() {
            "a firing reserved"
        } else {
            return None;
        };
        let held = HeldWaiting {
            words: format!("the net has {has} and is held by {who}"),
            path: Vec::new(),
            token: None,
            holder,
        };
        Some((held, net))
    }

    /// The first firing reserved in this net, by id, or else in a net
    /// inside it, at rest or taken, in walk order: the way down to its net,
    /// and it with its transition. A firing between tries is not among them,
    /// nor one whose cancel was asked, which never launches (`firing.md` 23).
    fn first_reserved(&self) -> Option<(Vec<PathStep>, (FiringId, TransitionId, String))> {
        if self.summary().reserved == 0 {
            return None;
        }
        let own = self
            .transitions
            .iter()
            .enumerate()
            .flat_map(|(index, slot)| {
                slot.flights
                    .iter()
                    .filter(|flight| flight.is_reserved() && !flight.cancel_asked())
                    .map(move |flight| (flight.id, index))
            })
            .min_by_key(|(id, _)| id.0);
        if let Some((firing, index)) = own {
            let transition = TransitionId::of(self.family(), index);
            let name = self.transitions[index].name.clone();
            return Some((Vec::new(), (firing, transition, name)));
        }
        let mut found = None;
        self.each_inside(&mut |inside| {
            if found.is_some() {
                return;
            }
            if let Some((mut path, reserved)) = inside.net.first_reserved() {
                path.insert(0, inside.step.clone());
                found = Some((path, reserved));
            }
        });
        found
    }

    /// What this net waits for on the clock, whatever is reserved, nothing
    /// here or in a net a deep step enters able to launch: where nothing is
    /// in flight and something a run at rest wakes for is due later
    /// ([`due_later`](Net::due_later)), the one it wakes for first. A
    /// recheck in this net or a net a step enters, held still by nothing,
    /// where one comes sooner, the first in the order a step comes to the
    /// nets ([`first_in_turns`](Net::first_in_turns)); else what is due
    /// first, and of things due together the one the run comes to first.
    /// Its round fails what is past its deadline and launches the tries due
    /// before anything is chosen, net by net down the tree
    /// ([`between_first_at`](Net::between_first_at)); then its choice fires
    /// a timed transition, in a net in the order a step comes to the nets,
    /// and of a net's own the one its choice takes
    /// ([`timed_first_at`](Net::timed_first_at)).
    fn clock_waiting(&self) -> Option<ClockWaiting> {
        if self.summary().flights > 0 {
            return None;
        }
        let due = self.due_later()?;
        let now = self.now();
        let mut recheck: Option<SystemTime> = None;
        self.first_in_turns(&mut |net| {
            if let Some((until, _)) = net.earliest_recheck().filter(|&(until, _)| until > now) {
                recheck = Some(recheck.map_or(until, |earliest| earliest.min(until)));
            }
            None::<()>
        });
        let found = match recheck.filter(|&recheck| recheck < due) {
            Some(at) => self.first_in_turns(&mut |net| {
                let (_, index) = net.earliest_recheck().filter(|&(until, _)| until == at)?;
                Some(net.due_here(index, at, DueKind::Recheck))
            }),
            None => self
                .between_within(&|net| {
                    let (index, kind) = net.between_first_at(due)?;
                    Some(net.due_here(index, due, kind))
                })
                .or_else(|| {
                    self.first_in_turns(&mut |net| {
                        let index = net.timed_first_at(due)?;
                        Some(net.due_here(index, due, DueKind::Fire))
                    })
                }),
        };
        // What a run wakes for at `due` is found where the kept readiness
        // found it.
        #[cfg(feature = "check-kept-answers")]
        assert!(found.is_some(), "what a run wakes for at {due:?} is found");
        let (path, here) = found?;
        Some(self.clock_said(path, here))
    }

    /// `due`, found down its path from this net, looked at from `seen`, as a
    /// [`ClockWaiting`], with the firing that holds its net where it has
    /// come due and waits until that lets go.
    fn due_waiting(&self, due: Due, seen: Seen<'_>) -> Option<OnClock> {
        let net = due
            .path
            .iter()
            .try_fold(self, |net, step| net.step_into(step))?;
        let mut here = net.due_here(due.transition.0 as usize, due.at, due.kind);
        let held = self.held_along(seen.held, &due.path);
        let holder = (due.at <= self.now() && waits_until_let_go(due.kind, held))
            .then(|| seen.from.net_holder(net.id, held, Some(due.kind)))
            .flatten();
        let Some(NetHolder {
            net: whose,
            mut holder,
            who,
        }) = holder
        else {
            let clock = self.clock_said(due.path, here);
            return Some(OnClock {
                clock,
                around: None,
            });
        };
        here.words = format!("{}, its net held by {who}", here.words);
        let way = match whose == self.id {
            true => Some(Vec::new()),
            false => self.find_way_in_hold(whose),
        };
        let around = way.is_none().then_some(whose);
        holder.path = way.map(|way| way.into_iter().map(|level| level.step).collect());
        Some(OnClock {
            clock: ClockWaiting {
                holder: Some(holder),
                ..self.clock_said(due.path, here)
            },
            around,
        })
    }

    /// The first thing due at or before the clock's reading, in this net,
    /// looked at from `seen`, or in a net inside it, at any depth, that waits
    /// until a firing lets go of its net
    /// ([`waits_until_let_go`]), whatever is in flight; among instants alike
    /// the one met first in walk order. `None` where nothing does.
    fn due_and_held(&self, seen: Seen<'_>) -> Option<Due> {
        if seen.held == HeldAs::Free && !self.holds_anything() {
            return None;
        }
        let mut found = Vec::new();
        self.held_dues(seen.held, self.now(), &mut Vec::new(), &mut found);
        found.sort_by_key(|(due, _)| due.at);
        found
            .into_iter()
            .find(|(due, held)| {
                let holder = seen.from.net_holder(due.net, *held, Some(due.kind));
                holder.is_some()
            })
            .map(|(due, _)| due)
    }

    /// Whether a firing of this net, or of a net inside it, or an abandoned
    /// function there, may hold a net.
    fn holds_anything(&self) -> bool {
        let summary = self.summary();
        self.holds_nets
            && (summary.flights + summary.waiting() > 0 || !summary.abandoned.is_empty())
    }

    /// The first thing due by `now` that waits until a firing lets go, of
    /// this net, at `path` and `held` so, and of each net inside it, in walk
    /// order, with how its net is held, into `found`.
    fn held_dues(
        &self,
        held: HeldAs,
        now: SystemTime,
        path: &mut Vec<PathStep>,
        found: &mut Vec<(Due, HeldAs)>,
    ) {
        if held != HeldAs::Free
            && let Some(due) = self
                .own_due(InFlight::NotInTime, &|kind| waits_until_let_go(kind, held))
                .filter(|due| due.at <= now)
        {
            let path = path.clone();
            found.push((Due { path, ..due }, held));
        }
        self.each_inside(&mut |inside| {
            let held = held.max(HeldAs::of(&inside));
            if held == HeldAs::Free && !inside.net.holds_anything() {
                return;
            }
            path.push(inside.step.clone());
            inside.net.held_dues(held, now, path, found);
            path.pop();
        });
    }

    /// How the net `path` leads down to from this one is held, this one
    /// `held` so.
    fn held_along(&self, held: HeldAs, path: &[PathStep]) -> HeldAs {
        let mut held = held;
        let mut at = Some(self);
        for step in path {
            let Some(net) = at else {
                break;
            };
            held = held.max(match step {
                PathStep::Subnet { place } if net.is_read_whole(*place) => HeldAs::Whole,
                PathStep::Subnet { place } if net.subnet_held_by(*place).is_some() => {
                    HeldAs::AtPort
                }
                PathStep::Token { place, token, .. } if net.in_use_or_taken(*place, *token) => {
                    HeldAs::ByToken
                }
                _ => HeldAs::Free,
            });
            at = net.step_into(step);
        }
        held
    }

    /// Whether the token `token` of `place` is out of its place, taken by a
    /// firing, or read there.
    fn in_use_or_taken(&self, place: PlaceId, token: TokenId) -> bool {
        crate::net::slot_of(&self.places, place).is_some_and(|slot| {
            slot.position(token)
                .is_none_or(|at| crate::place::is_read(&slot.tokens[at].1))
        })
    }

    /// The firing of this net, or of a net inside it, that holds the net
    /// `held` so, a net inside this one: the first
    /// [`net_held_by`](Net::net_held_by) lists, for one held by a token; for
    /// one held at a port, the first
    /// [`holding_subnets`](Net::holding_subnets) lists for the subnets it is
    /// or is inside: the first to take hold (`time.md` 20). `None` where none is listed, as
    /// while the thread of a firing that has ended still has its tokens.
    /// For a deadline that is `due` there, it is the first of those that read the whole
    /// subnet, which alone hold it up.
    fn net_holder(&self, net: NetId, held: HeldAs, due: Option<DueKind>) -> Option<NetHolder> {
        // Why the function was abandoned that keeps a subnet it was handed whole.
        let mut kept_whole = None;
        let (side, firing, index) = match held {
            HeldAs::Free => return None,
            HeldAs::ByToken => {
                let first = *self.net_held_by(net).first()?;
                let side = self.net_in_tree(first.net)?;
                (side, first.firing, first.transition.0 as usize)
            }
            HeldAs::AtPort | HeldAs::Whole => {
                let mut subnets = Vec::new();
                let mut at = self;
                for level in self.find_way_in_hold(net)? {
                    if let PathStep::Subnet { place } = level.step {
                        subnets.push((at, place));
                    }
                    at = at.step_into(&level.step)?;
                }
                let reads = |(which, each): &(usize, crate::outside::Found<'_>)| {
                    let (net, place) = subnets[*which];
                    net.reads_whole(each.transition, place)
                };
                let holding = Net::holding_at_ports(&subnets);
                // A loan is no firing, and nothing tells when it is dropped.
                let holding = holding
                    .into_iter()
                    .filter(|(_, each)| !matches!(each.kept, Some(crate::KeptBy::Loan)));
                let mut holding = holding
                    .filter(|each| !matches!(due, Some(DueKind::Deadline(_))) || reads(each));
                let (which, first) = holding.next()?;
                if let Some(crate::KeptBy::Function(kind)) = first.kept {
                    kept_whole = Some(kind);
                }
                let side = subnets[which].0;
                (side, first.firing, first.transition.0 as usize)
            }
        };
        let slot = &side.transitions[index];
        let flight = slot.flight(firing);
        let took = held != HeldAs::ByToken
            || flight.is_some_and(|flight| side.any_carries(&flight.consumed, net));
        // Both the function of its last try and the firing, between tries, hold it.
        let beside = match held {
            HeldAs::ByToken => side.kept_beside(firing, net),
            _ => kept_whole,
        };
        let state = match flight {
            None => HolderState::Keeps,
            Some(_) if beside.is_some() => HolderState::Keeps,
            Some(_) if !took => HolderState::Reads,
            Some(flight) => flight.under_way().into(),
        };
        let whose = format!(
            "{} of net {:?}",
            crate::error::firing_of(firing, &slot.name),
            side.display_name()
        );
        let kept = |kind| {
            let how = crate::error::abandoned_how(kind);
            format!("the function of {whose}, abandoned when its firing {how}, until it returns")
        };
        let who = match (flight, beside) {
            (Some(flight), Some(kind)) => format!(
                "{}, and by the firing, between tries, {}",
                kept(kind),
                flight.under_way().until()
            ),
            (Some(flight), None) => format!("{whose}, {}", flight.under_way().until()),
            (None, _) => {
                let mut abandoned = side.abandoned.iter();
                let each = abandoned.find(|each| each.net == side.id && each.firing == firing)?;
                kept(each.kind)
            }
        };
        Some(NetHolder {
            net: side.id,
            holder: WaitingHolder {
                firing,
                transition: TransitionId::of(side.family(), index),
                name: slot.name.clone(),
                path: None,
                state,
                cancel_asked: flight.is_some_and(crate::transition::Flight::cancel_asked),
            },
            who,
        })
    }

    /// [`net_holder`](Net::net_holder), with the net it is a firing of and the
    /// way down there from this one.
    pub(crate) fn holder_with_path(
        &self,
        net: NetId,
        held: HeldAs,
    ) -> Option<(&Net, Vec<PathStep>, WaitingHolder, String)> {
        let found = self.net_holder(net, held, None)?;
        let side = self.net_in_tree(found.net)?;
        let way = match found.net == self.id {
            true => Vec::new(),
            false => self.find_way_in_hold(found.net)?,
        };
        let path = way.into_iter().map(|level| level.step).collect();
        Some((side, path, found.holder, found.who))
    }

    /// The net `id`: this one, or one inside it at any depth, in a token a
    /// firing took too.
    fn net_in_tree(&self, id: NetId) -> Option<&Net> {
        if self.id == id {
            return Some(self);
        }
        self.find_way_in_hold(id)?
            .iter()
            .try_fold(self, |net, level| net.step_into(&level.step))
    }

    /// `what`, due at `at`, of this net's transition at `index`.
    pub(crate) fn due_here(&self, index: usize, at: SystemTime, what: DueKind) -> DueHere {
        let slot = &self.transitions[index];
        let switched_off = matches!(what, DueKind::Deadline(id) if !slot.switched_on
            && slot.flight(id).is_some_and(|flight| flight.is_between_tries()));
        DueHere {
            at,
            what,
            transition: TransitionId::of(self.family(), index),
            name: slot.name.clone(),
            switched_off,
            words: self.own_due_words(index, at, what),
        }
    }

    /// `here`, in the net `path` leads to, as this net tells it.
    fn clock_said(&self, path: Vec<PathStep>, here: DueHere) -> ClockWaiting {
        ClockWaiting {
            words: format!(
                "waits for the clock: {}{}",
                here.words,
                self.where_said(&path)
            ),
            at: here.at,
            what: here.what,
            transition: here.transition,
            name: here.name,
            path,
            switched_off: here.switched_off,
            holder: None,
        }
    }

    /// The first firing between tries whose transition is switched off,
    /// this net's own, else one in a net at rest inside it that no firing
    /// here holds still, at any depth, a driven one included, in
    /// walk order.
    fn switch_waiting(&self) -> Option<SwitchWaiting> {
        let (path, (firing, transition, name)) = self.between_within(&|net| {
            let (firing, index) = net.switched_off_between_tries()?;
            let name = net.transitions[index].name.clone();
            Some((firing, TransitionId::of(net.family(), index), name))
        })?;
        Some(SwitchWaiting {
            words: format!(
                "{}{}",
                held_by_switch(firing, &name),
                self.where_said(&path)
            ),
            firing,
            transition,
            name,
            path,
        })
    }

    /// The first transition of this net, at `path` from `top`, the net
    /// asked, or of a net its deep step enters, kept enabled and unable to
    /// launch for a token in use, or an amount being read ([`token_in_use`](Net::token_in_use)). The
    /// nets in walk order, each net's transitions in declaration order.
    fn tokens_within(&self, top: &Net, path: &mut Vec<PathStep>) -> Option<FreeTokenWaiting> {
        for index in 0..self.transitions.len() {
            if !self.kept_enabled(index) || self.kept_can_launch(index) {
                continue;
            }
            let transition = TransitionId::of(self.family(), index);
            if let Some(held) = self.token_in_use(transition) {
                return Some(self.free_token(top, path, index, held));
            }
        }
        for member in self.members() {
            let Some(inner) = self.member(member) else {
                continue;
            };
            // Nothing enabled in there, at any depth, or a net held still.
            if !inner.readiness().busy || self.held(&member) {
                continue;
            }
            path.push(self.member_step(&member));
            let found = inner.tokens_within(top, path);
            path.pop();
            if found.is_some() {
                return found;
            }
        }
        None
    }

    /// The transition at `index` of this net, at `path` from `top`, waits
    /// for the token `held`: the words a refusal to fire it gives, said
    /// where, and the same as values.
    pub(crate) fn free_token(
        &self,
        top: &Net,
        path: &[PathStep],
        index: usize,
        held: Held,
    ) -> FreeTokenWaiting {
        let name = self.transitions[index].name.clone();
        let (place, id, token_use, holder, who, why) = match held {
            Held::Amount(held) => return self.waits_for_a_read(top, path, index, &held),
            Held::Subnet(held) => return self.waits_for_a_subnet(top, path, *held),
            Held::Read(place, id, takes) => {
                let token_use = if takes {
                    TokenUse::Take
                } else {
                    TokenUse::Handed
                };
                let what = token_use_words(token_use);
                let found = self.token_holder(place, id);
                let who = match &found {
                    Some(found) => found.said(what),
                    None => {
                        format!("a firing of a net around this one reads {what}, until it lands")
                    }
                };
                let keeps = found
                    .as_ref()
                    .is_some_and(|found| found.abandoned.is_some());
                let between_tries = found.as_ref().is_some_and(|found| found.between_tries);
                let why = match (takes, keeps) {
                    (true, true) => crate::error::abandoned_token_why(between_tries),
                    _ => crate::error::waits_for_a_read(takes, keeps, between_tries),
                };
                let of_a_loan = found.as_ref().is_some_and(|found| found.loan);
                let why = (!of_a_loan).then_some(why);
                let holder = found.map(|found| found.under(path));
                (place, id, token_use, holder, who, why)
            }
            Held::Inside {
                inside,
                place,
                carrier,
                token_use,
                ..
            } => {
                let id = match inside.path.first() {
                    Some(PathStep::Token { token, .. }) => *token,
                    _ => unreachable!("a carrier's way begins with its token"),
                };
                let (who, why) = carrier_said(
                    &inside.name,
                    inside.under_way,
                    (
                        &inside.net_name,
                        (inside.path.len() > 1).then_some(carrier.as_str()),
                    ),
                    token_use,
                    &self.place_said(place),
                );
                let holder = WaitingHolder {
                    firing: inside.firing,
                    transition: inside.transition,
                    name: inside.name,
                    path: Some(below(path, &self.way_by_ports(inside.path))),
                    state: inside.under_way.into(),
                    cancel_asked: inside.cancel_asked,
                };
                (place, id, token_use, Some(holder), who, Some(why))
            }
        };
        let why = why.map_or_else(String::new, |why| format!(", and {why}"));
        FreeTokenWaiting {
            words: format!(
                "transition {name:?} waits for a free token: {who}{why}{}",
                top.where_said(path)
            ),
            transition: TransitionId::of(self.family(), index),
            name,
            path: path.to_vec(),
            token: Some(self.waiting_token(place, id)),
            amount: None,
            token_use,
            holder,
        }
    }

    /// [`free_token`](Net::free_token), where the transition waits for a subnet that a read
    /// arc reads whole.
    fn waits_for_a_subnet(
        &self,
        top: &Net,
        path: &[PathStep],
        held: crate::SubnetInUse,
    ) -> FreeTokenWaiting {
        let way = held.holder.path.clone().unwrap_or_default();
        FreeTokenWaiting {
            words: format!("{held}{}", top.where_said(path)),
            transition: held.transition,
            path: path.to_vec(),
            token: Some(WaitingToken {
                place: held.place,
                name: held.place_name,
                subnet: None,
                id: None,
            }),
            amount: None,
            token_use: match held.would {
                Some(_) => TokenUse::Change,
                None => TokenUse::Read,
            },
            holder: Some(WaitingHolder {
                path: Some(below(path, &self.way_by_ports(way))),
                ..held.holder
            }),
            name: held.name,
        }
    }

    /// [`free_token`](Net::free_token), where the transition waits for the
    /// amount `held`, which other firings read.
    fn waits_for_a_read(
        &self,
        top: &Net,
        path: &[PathStep],
        index: usize,
        held: &AmountHeld,
    ) -> FreeTokenWaiting {
        let slot = &self.transitions[index];
        let reads = self.reads_most(held.place);
        let between_tries = reads.as_ref().is_some_and(|reads| reads.between_tries);
        let reader = reads.as_ref().and_then(|reads| {
            let (_, name) = reads.transition.as_ref()?;
            Some((reads.firing, &**name))
        });
        let of = (reads.as_ref())
            .and_then(|reads| self.step_into(reads.path.first()?))
            .map_or_else(String::new, |net| {
                format!(" of net {:?}", net.display_name())
            });
        FreeTokenWaiting {
            words: format!(
                "{}{of}{}{}{}{}",
                waiting_words(&slot.name, reader),
                reads_words(held.reading, held.present, (between_tries, false)),
                self.place_said(held.place),
                held.words(slot, between_tries),
                top.where_said(path)
            ),
            transition: TransitionId::of(self.family(), index),
            name: slot.name.clone(),
            path: path.to_vec(),
            token: None,
            amount: Some(WaitingAmount {
                place: held.place,
                name: self.place_name(held.place),
                subnet: self.places[held.place.0 as usize]
                    .meta
                    .window
                    .map(|window| self.place_name(window.subnet)),
                amount: held.asked,
            }),
            token_use: TokenUse::Take,
            holder: reads.and_then(|reads| {
                let (transition, name) = reads.transition?;
                Some(WaitingHolder {
                    firing: reads.firing,
                    transition,
                    name,
                    path: Some(below(path, &reads.path)),
                    state: HolderState::Reads,
                    cancel_asked: reads.cancel_asked,
                })
            }),
        }
    }

    /// The first net held still with something enabled, at any depth
    /// ([`enabled_deep`](Net::enabled_deep)), in a token of this net, inside
    /// `above` and at `path` from `top`, or of a net its deep step enters,
    /// in walk order: one that a firing reads, or that an abandoned function
    /// or a loan not yet dropped keeps. A driven place's nets are not looked
    /// at, nor a subnet a firing holds at a port.
    fn held_within(
        &self,
        above: Option<&Above<'_>>,
        top: &Net,
        path: &mut Vec<PathStep>,
    ) -> Option<HeldWaiting> {
        for member in self.members() {
            let Some(inner) = self.member(member) else {
                continue;
            };
            // Nothing enabled in there, at any depth: nothing waits.
            if !inner.readiness().busy {
                continue;
            }
            match member.at {
                At::Token { token, .. } if self.held(&member) => {
                    if !inner.enabled_deep() {
                        continue;
                    }
                    let at = (PlaceId(member.place as u32), token);
                    if let Some(kept) = self.kept_by(above, at.0, token) {
                        return Some(self.held_there(at, "something enabled", kept, top, path));
                    }
                }
                At::Subnet if self.held(&member) => {
                    // One that a firing under way holds is told of as that lands.
                    let place = PlaceId(member.place as u32);
                    let at = (place, crate::place::whole_subnet(place));
                    let kept = (self.is_read_whole(place) && inner.enabled_deep())
                        .then(|| self.token_holder(at.0, at.1))
                        .flatten()
                        .filter(|found| found.holder.state == HolderState::Keeps);
                    if let Some(found) = kept {
                        let who = found.said("the whole subnet");
                        let kept = (0, found.holder, who);
                        return Some(self.held_there(at, "something enabled", kept, top, path));
                    }
                    continue;
                }
                _ => {
                    let step = self.member_step(&member);
                    path.push(step.clone());
                    let around = Above {
                        net: self,
                        step: &step,
                        above,
                    };
                    let found = inner.held_within(Some(&around), top, path);
                    path.pop();
                    if found.is_some() {
                        return found;
                    }
                }
            }
        }
        None
    }

    /// The first net with a firing in flight, at any depth, in a token of this
    /// net, inside `above` and at `path` from `top`, or of a net inside it, a
    /// driven place's included, in walk order, that an abandoned function or
    /// a loan not yet dropped keeps: what keeps that firing from landing.
    fn held_in_flight(
        &self,
        above: Option<&Above<'_>>,
        top: &Net,
        path: &mut Vec<PathStep>,
    ) -> Option<HeldWaiting> {
        let mut first = None;
        self.each_at_work(&mut |inside, summary| {
            if first.is_some() || summary.flights == 0 {
                return;
            }
            if let PathStep::Token { place, token, .. } = inside.step
                && inside.held
                && let Some(kept) = self.kept_by(above, place, token)
            {
                let at = (place, token);
                first = Some(self.held_there(at, "a firing in flight", kept, top, path));
                return;
            }
            path.push(inside.step.clone());
            let around = Above {
                net: self,
                step: &inside.step,
                above,
            };
            first = inside.net.held_in_flight(Some(&around), top, path);
            path.pop();
        });
        first
    }

    /// A net of the token at `at` of this net, at `path` from `top`, that has
    /// `what` in it and is held still by what [`kept_by`](Net::kept_by) found.
    fn held_there(
        &self,
        (place, token): (PlaceId, TokenId),
        what: &str,
        (up, holder, who): (usize, WaitingHolder, String),
        top: &Net,
        path: &[PathStep],
    ) -> HeldWaiting {
        let way = &path[..path.len() - up];
        HeldWaiting {
            words: match crate::place::is_whole_subnet(token) {
                true => format!(
                    "the subnet of {:?} has {what} and is held still: {who}{}",
                    self.place_name(place),
                    top.where_said(path)
                ),
                false => format!(
                    "a net of token {token} of place {:?} has {what} and is held still: {who}{}",
                    self.place_name(place),
                    top.where_said(path)
                ),
            },
            path: path.to_vec(),
            token: Some(self.waiting_token(place, token)),
            holder: WaitingHolder {
                path: holder.path.as_deref().map(|inner| below(way, inner)),
                ..holder
            },
        }
    }

    /// What keeps the token `token` of `place`, this net being inside `above`:
    /// the first firing of this net that reads it, or whose abandoned function
    /// or a loan not yet dropped keeps it, or else, at a port, of the net
    /// around. How many nets up that is, the holder as that net tells it, and
    /// who in words.
    fn kept_by(
        &self,
        mut above: Option<&Above<'_>>,
        mut place: PlaceId,
        token: TokenId,
    ) -> Option<(usize, WaitingHolder, String)> {
        let (mut net, mut up) = (self, 0);
        loop {
            if let Some(found) = net.token_holder(place, token) {
                let who = found.said("the token that carries it");
                return Some((up, found.holder, who));
            }
            let around = above?;
            let PathStep::Subnet { place: subnet } = *around.step else {
                return None;
            };
            let onto = |slot: &crate::place::PlaceSlot| {
                let window = slot.meta.window;
                window.is_some_and(|window| window.subnet == subnet && window.port == place)
            };
            place = PlaceId(around.net.places.iter().position(onto)? as u32);
            (net, above, up) = (around.net, around.above, up + 1);
        }
    }

    /// Whether a transition of this net, or of a net its deep step would
    /// enter and nothing here holds still, at any depth, is enabled as
    /// kept.
    pub(crate) fn enabled_deep(&self) -> bool {
        (0..self.transitions.len()).any(|index| self.kept_enabled(index))
            || self.members().into_iter().any(|member| {
                !self.held(&member) && self.member(member).is_some_and(Net::enabled_deep)
            })
    }

    /// The first firing that holds the token `token` of `place`, in the order
    /// [`token_held_by`](Net::token_held_by) lists them: of this net's that read it
    /// and the functions it abandoned that keep it and, for the place this net has
    /// for a port of one of its subnet places, of the subnet's, with the way down to
    /// it, the one launched first, by the net's clock, and at the same instant this
    /// net's, then the lower firing id; else the firing whose function was handed a
    /// loan of it not yet dropped, this net's first. `None` for a
    /// firing of a net around this one, which no net sees.
    pub(crate) fn token_holder(&self, place: PlaceId, token: TokenId) -> Option<TokenHolder> {
        let own = self.own_holder(place, token);
        let port = self.port_of_window(place);
        let inside = port.and_then(|(subnet, port)| subnet.own_holder(port, token));
        let of_the_subnet = match (&own, &inside) {
            (Some((launched_at, _)), Some((inside, _))) => inside < launched_at,
            (own, inside) => own.is_none() && inside.is_some(),
        };
        let found = if of_the_subnet { inside } else { own };
        let (of_the_subnet, mut found) = match found {
            Some((_, found)) => (of_the_subnet, found),
            None => match (self.own_loan(place, token), port) {
                (Some(loan), _) => (false, loan),
                (None, Some((subnet, port))) => (true, subnet.own_loan(port, token)?),
                (None, None) => return None,
            },
        };
        if of_the_subnet {
            let window = self.places[place.0 as usize].meta.window?;
            let seat = [PathStep::Subnet {
                place: window.subnet,
            }];
            found.of = format!(" of net {:?}", port?.0.display_name());
            found.holder = found.under(&seat);
        }
        Some(found)
    }

    /// The first firing of this net that holds the token `token` of its place
    /// `place`, with when it was launched: one that reads it, or whose abandoned
    /// function keeps it.
    fn own_holder(&self, place: PlaceId, token: TokenId) -> Option<(SystemTime, TokenHolder)> {
        let wanted = (place, token);
        let reading = self
            .transitions
            .iter()
            .enumerate()
            .flat_map(|(index, slot)| {
                slot.flights
                    .iter()
                    .filter(|flight| flight.reading.contains(&wanted))
                    .map(move |flight| (flight.reserved_at, flight.id, index, None))
            });
        // A firing between tries, whose last try's function was abandoned, is met
        // first as the firing that reads, launched no later: both keep the token.
        let keeping = self
            .abandoned
            .iter()
            .filter(|each| each.net == self.id && each.held.contains(&wanted))
            .map(|each| {
                let index = each.transition.0 as usize;
                (each.launched_at, each.firing, index, Some(each.kind))
            });
        let first = reading
            .chain(keeping)
            .min_by_key(|&(launched_at, firing, ..)| (launched_at, firing.0));
        let (launched_at, firing, index, abandoned) = first?;
        let abandoned = abandoned.or_else(|| self.abandoned_holding(wanted, firing));
        Some((launched_at, self.as_holder(firing, index, abandoned, false)))
    }

    /// The first firing of this net whose function was handed a loan, not yet
    /// dropped, of the token `token` of its place `place`.
    fn own_loan(&self, place: PlaceId, token: TokenId) -> Option<TokenHolder> {
        let mut loans = self.loaned.iter();
        let loan = loans.find(|each| each.held.contains(&(place, token)))?;
        Some(self.as_holder(loan.firing, loan.transition.0 as usize, None, true))
    }

    /// `firing` of the transition at `index` of this net, as it holds a token: it
    /// reads it, its function was `abandoned` and keeps it, or a `loan` does.
    fn as_holder(
        &self,
        firing: FiringId,
        index: usize,
        abandoned: Option<FailureKind>,
        loan: bool,
    ) -> TokenHolder {
        TokenHolder {
            holder: WaitingHolder {
                firing,
                transition: TransitionId::of(self.family(), index),
                name: self.transitions[index].name.clone(),
                path: Some(Vec::new()),
                state: if abandoned.is_some() || loan {
                    HolderState::Keeps
                } else {
                    HolderState::Reads
                },
                cancel_asked: self.cancel_asked_of(firing),
            },
            abandoned,
            loan,
            between_tries: (self.transitions[index].flight(firing))
                .is_some_and(crate::transition::Flight::is_between_tries),
            of: String::new(),
        }
    }

    /// What the transition at `index` waits for along the first of its arcs,
    /// in declaration order, that needs a token and whose filter accepts only
    /// one with nothing in flight inside, where that has accepted none and
    /// refused one for the work inside it alone ([`waits_inside`]), with the
    /// words a refusal to fire it gives. `None` for a transition with a
    /// binding, one switched off or with no room for another firing, which was
    /// asked nothing. Read from the notes of its answer: no designer's
    /// function is asked again.
    pub(crate) fn work_inside(&self, index: usize) -> Option<(WorkInside, String)> {
        let slot = &self.transitions[index];
        let asks = |arc: usize| slot.filters[arc].as_ref().is_some_and(Filter::asks_inside);
        if !(0..slot.inputs.len()).any(asks)
            || !slot.switched_on
            || slot.room() == 0
            || self.kept_enabled(index)
        {
            return None;
        }
        (0..slot.inputs.len()).find_map(|arc| {
            let (place, kind) = slot.inputs[arc];
            // An arc that needs no token keeps its transition waiting for
            // nothing.
            if !asks(arc) || !kind.requires_presence() {
                return None;
            }
            let at = self.with_notes(index, |notes| waits_inside(self, slot, arc, notes))?;
            let holder = crate::net::arc_slot(&self.places, place)?;
            let (token, value) = holder.tokens.get(at)?;
            let whole = self.places[place.0 as usize].meta.subnet;
            let (name, carrier, inside) = (holder.meta.nested?.nets)(&**value)
                .into_iter()
                .find_map(|(name, net)| Some((name, net, net.first_in_flight_deep()?)))?;
            let within = match inside.path.is_empty() {
                true => String::new(),
                false => format!(", a net inside net {:?}", carrier.display_name()),
            };
            let there = self.place_said(place);
            let (what, carries) = match whole {
                true => (
                    format!("work in the subnet of {:?}", self.place_name(place)),
                    String::new(),
                ),
                false => (
                    "work inside a token".to_owned(),
                    format!(", which token {token} at {there} carries"),
                ),
            };
            let words = format!(
                "it waits for {what} to end: a firing of transition {:?} is in flight in net \
                 {:?}{within}{carries}, until it lands",
                inside.name, inside.net_name,
            );
            let step = match whole {
                true => PathStep::Subnet { place },
                false => PathStep::Token {
                    place,
                    token: *token,
                    net: name.to_owned(),
                },
            };
            let way = std::iter::once(step).chain(inside.path).collect();
            let work = WorkInside {
                arc: slot.input_names[arc].clone(),
                token: self.waiting_token(place, *token),
                holder: WaitingHolder {
                    firing: inside.firing,
                    transition: inside.transition,
                    name: inside.name,
                    path: Some(self.way_by_ports(way)),
                    state: HolderState::InFlight,
                    cancel_asked: inside.cancel_asked,
                },
            };
            Some((work, words))
        })
    }

    /// Why the first token on account of which the transition at `index` has no
    /// binding has one of the library's keys false, where a designer's function
    /// failed in a net it carries ([`held_back_for_a_key`](Net::held_back_for_a_key)).
    /// What failed fails again with nothing asked in the piece of work under way.
    pub(crate) fn failure_inside(&self, index: usize) -> Option<FailureInside> {
        let (place, holder, at, key) = self.held_back_for_a_key(index, ForAKey::NotJudged)?;
        let (token, value) = holder.tokens.get(at)?;
        let verdict = key.of_value(&holder.meta, &**value, (place, *token));
        let failure = verdict.failure?;
        Some(FailureInside {
            key: key.name(),
            token: self.waiting_token(place, *token),
            path: self.way_by_ports(failure.path),
            net: failure.net,
            what: failure.what,
            error: failure.error,
        })
    }

    /// The first token on account of which the transition at `index` has no binding,
    /// as it lacks the key `completed`: its nets declare no completion criteria
    /// ([`held_back_for_a_key`](Net::held_back_for_a_key)).
    pub(crate) fn no_completion_criteria(&self, index: usize) -> Option<WaitingToken> {
        let (place, holder, at, _) = self.held_back_for_a_key(index, ForAKey::Absent)?;
        let (token, _) = holder.tokens.get(at)?;
        Some(self.waiting_token(place, *token))
    }

    /// The first token on account of which the transition at `index` has no binding,
    /// for one of the library's keys and `why`: one that the filter of an arc refused
    /// for that, the arc lacking a token, or one that an inhibitor arc counts for
    /// that, where that closes it ([`held_back_for_a_key`]); as its place, the slot
    /// that holds it, its position there and the key. `None` for a transition with a
    /// binding, or that a place's limit alone holds back, and where a designer's
    /// filter fails of a token that no search came to, as nothing says then whether
    /// the first is the reason. Read from the notes of its answer.
    fn held_back_for_a_key(
        &self,
        index: usize,
        why: ForAKey,
    ) -> Option<(PlaceId, &crate::place::PlaceSlot, usize, NetKey)> {
        if !self.kept.reads_net_keys() || self.kept_enabled(index) {
            return None;
        }
        let slot = &self.transitions[index];
        let found = || self.with_notes(index, |notes| held_back_for_a_key(self, slot, notes, why));
        let (arc, at, key) = catch_unwind(AssertUnwindSafe(found)).ok().flatten()?;
        let (place, _) = slot.inputs[arc];
        Some((place, crate::net::arc_slot(&self.places, place)?, at, key))
    }

    /// The token `id` of this net's `place`, as a [`Waiting`] names it.
    fn waiting_token(&self, place: PlaceId, id: TokenId) -> WaitingToken {
        let subnet = self
            .places
            .get(place.0 as usize)
            .and_then(|slot| slot.meta.window)
            .map(|window| self.place_name(window.subnet));
        let whole = self.places[place.0 as usize].meta.subnet;
        WaitingToken {
            place,
            name: self.place_name(place),
            subnet,
            id: (!whole).then_some(id),
        }
    }

    /// A place of this net, in words: `place "Door"`, or `port "Lobby" of
    /// subnet place "Level 3"` for the place it has for a port.
    fn place_said(&self, place: PlaceId) -> String {
        let window = self
            .places
            .get(place.0 as usize)
            .and_then(|slot| slot.meta.window);
        let subnet = window.map(|window| self.place_name(window.subnet));
        said_at(&self.place_name(place), subnet.as_deref())
    }

    /// `way`, down from this net, with a first step through the place this
    /// net has for a port of one of its subnet places written as the path
    /// goes: into the subnet, then through the port.
    fn way_by_ports(&self, mut way: Vec<PathStep>) -> Vec<PathStep> {
        let window = way
            .first()
            .and_then(|step| self.places.get(step.place().0 as usize))
            .and_then(|slot| slot.meta.window);
        if let (Some(window), Some(PathStep::Token { place, .. })) = (window, way.first_mut()) {
            *place = window.port;
            way.insert(
                0,
                PathStep::Subnet {
                    place: window.subnet,
                },
            );
        }
        way
    }

    /// Where `path` leads from this net, said after words about the net it
    /// leads to, innermost first, once for each step: ` (in the net "cabin"
    /// of token 1 of place "Depot")`, ` (in the net of token 1 of place
    /// "Tills")` for a token that is itself a net, ` (in the net of the
    /// subnet place "Desk")`.
    pub(crate) fn where_said(&self, path: &[PathStep]) -> String {
        let mut said = Vec::with_capacity(path.len());
        let mut at = Some(self);
        for step in path {
            let place = at.map_or_else(
                || step.place().to_string(),
                |net| net.place_name(step.place()),
            );
            let token = match step {
                PathStep::Token { token, net, .. } => Some((*token, net.as_str())),
                PathStep::Subnet { .. } => None,
            };
            said.push(crate::thread_limit::step_said(&place, token));
            at = at.and_then(|net| net.step_into(step));
        }
        said.reverse();
        said.concat()
    }
}

/// The way `way` from a net that `above` leads to, from the net above.
pub(crate) fn below(above: &[PathStep], way: &[PathStep]) -> Vec<PathStep> {
    above.iter().chain(way).cloned().collect()
}

/// The net around one looked at, and those around it
/// ([`held_in_flight`](Net::held_in_flight)).
struct Above<'n> {
    net: &'n Net,
    /// The step from it down to the net looked at.
    step: &'n PathStep,
    above: Option<&'n Above<'n>>,
}

impl TokenHolder {
    /// The holder as the net `above` leads down from tells it: always with a
    /// way down, as it is found in the token's net or a subnet of that.
    pub(crate) fn under(&self, above: &[PathStep]) -> WaitingHolder {
        WaitingHolder {
            path: self.holder.path.as_deref().map(|way| below(above, way)),
            ..self.holder.clone()
        }
    }

    /// Who holds `what`, a token, in words: `firing 1 of transition "Look"
    /// reads a token it would take, until it lands`, or `the function of
    /// firing 1 of transition "Look", abandoned when its firing ran out of
    /// time, was handed a token it would take, until it returns`, or `a loan that
    /// firing 1 of transition "Look" was handed keeps a token it would take, until
    /// it is dropped`.
    fn said(&self, what: &str) -> String {
        let firing = crate::error::firing_of(self.holder.firing, &self.holder.name);
        let of = &self.of;
        if self.loan {
            return format!(
                "a loan that {firing}{of} was handed keeps {what}, until it is dropped"
            );
        }
        match self.abandoned {
            Some(kind) => {
                let how = crate::error::abandoned_how(kind);
                format!(
                    "the function of {firing}{of}, abandoned when its firing {how}, was handed \
                     {what}, {}",
                    crate::error::kept_until(self.between_tries)
                )
            }
            None => {
                let (stage, until) = crate::error::reads_until(self.between_tries);
                format!("{firing}{of}{stage} reads {what}, {until}")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        HolderState, Lent, Net, NetBuilder, PathStep, ReadArc, TakeArc, TokenUse, Waiting,
    };

    /// A carrier whose net has a firing reserved is told so, its holder
    /// reserved. No answer of [`Net::waiting`] comes to it, a reservation
    /// anywhere in the tree being told first, so the walk is asked
    /// directly.
    #[test]
    fn a_carrier_whose_net_has_a_firing_reserved_is_told_so() {
        let mut ship = NetBuilder::new();
        let hold = ship.place::<u32>("Hold");
        ship.seed(hold, [1]);
        let inspect = ship
            .transition(
                "Inspect",
                (ReadArc::new(hold).named("hold"),),
                (),
                |_: &u32| {},
            )
            .waits_for_launch()
            .id();
        let mut b = NetBuilder::new();
        let yard = b.place_nested::<Net>("Yard");
        b.seed(yard, [ship.build().unwrap()]);
        let unload = b
            .transition(
                "Unload",
                (TakeArc::new(yard).named("ship"),),
                (),
                |_: Lent<Net>| {},
            )
            .id();
        let mut net = b.build().unwrap();
        let carrier = net.tokens(yard.id()).next().unwrap().0;
        let reserved = net
            .nested_scope(yard.id(), carrier, |nets| nets[0].1.fire(inspect))
            .unwrap()
            .unwrap()
            .expect("reserved");
        assert!(matches!(net.waiting(), Some(Waiting::Launch(_))));
        let held = net.token_in_use(unload).expect("the ship is in use");
        let free = net.free_token(&net, &[], unload.0 as usize, held);
        assert_eq!(free.token_use, TokenUse::Take);
        let holder = free.holder.expect("Inspect holds it");
        assert_eq!(
            (holder.firing, holder.transition, holder.state),
            (reserved.id(), inspect, HolderState::Reserved)
        );
        assert_eq!(
            holder.path,
            Some(vec![PathStep::Token {
                place: yard.id(),
                token: carrier,
                net: String::new()
            }])
        );
        let ship_net = net.nested(yard.id(), carrier).unwrap()[0].1.id();
        assert_eq!(
            free.words,
            format!(
                "transition \"Unload\" waits for a free token: a firing of transition \
                 \"Inspect\" is reserved in net \"{ship_net:?}\", which a token it would take at \
                 place \"Yard\" carries, until it lands or is cancelled, and an arc that takes \
                 passes over a token whose net, at any depth, has a firing reserved, unless \
                 every token the arc takes is passed on, so that the firing lands in the tree it \
                 began in, or the arc declares that it cancels what is reserved. Fire it again \
                 once that firing has landed or has been cancelled"
            )
        );
    }
}
