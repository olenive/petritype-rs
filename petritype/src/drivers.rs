//! Loops that drive a net: run it to quiescence, or until it is stopped.
//!
//! A driver is *thin*. It owns no state of its own and adds no
//! semantics: it is a loop over what [`Net`] already does (an unnamed
//! [`fire`](Net::fire), waited for, for the sequential one; each net's
//! maximal [`step`](Net::step), its transition functions on threads of the
//! run, and the landings [`catch_up`](Net::catch_up) makes, for the
//! concurrent one), plus a decision about when to stop and what to do about
//! a failure. A run takes over the firings in flight in its net when it
//! starts, and those its `each_round` launches, and lands them. Everything
//! it knows is in its arguments and everything it did is in the
//! [`RunSummary`] it returns, so two calls in a row continue each other
//! exactly as far as the net's own marking says they do.
//!
//! ```
//! use petritype::drivers::{self, Limits, Mode};
//! use petritype::{Counts, Lent, NetBuilder, TakeArc};
//!
//! let mut b = NetBuilder::new();
//! let inbox = b.place::<u32>("Inbox");
//! let middle = b.place::<u32>("Middle");
//! let out = b.place::<u32>("Out");
//! b.seed(inbox, [1, 2, 3]);
//! b.transition("Double", (TakeArc::new(inbox).named("inbox"),), (middle.named("middle"),), |n: Lent<u32>| (*n * 2,));
//! b.transition("AddOne", (TakeArc::new(middle).named("middle"),), (out.named("out"),), |n: Lent<u32>| (*n + 1,));
//! let mut net = b.build()?;
//!
//! // Three tokens down a two-stage chain: six firings, then nothing left.
//! let summary = drivers::run(&mut net, Mode::Sequential, Limits::default())?;
//! assert!(summary.quiesced);
//! assert_eq!(summary.counts, Counts { reserved: 6, launched: 6, landed: 6, failed: 0 });
//! assert_eq!(net.count(out.id()), 3);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! # The two modes
//!
//! [`Mode::Sequential`] is an unnamed [`fire`](Net::fire), waited for, in a
//! loop: one transition at a time, chosen by the net's
//! [selector](crate::NetBuilder::selector) among
//! the [firable](crate::TransitionStatus::firable) ones, each firing complete before the next
//! begins, and, if its tokens carry nets of their own
//! ([`Nested`](crate::Nested)), the inner nets' firings in the order their
//! places' [`Stepping`](crate::Stepping) rules give. The tries due launch
//! before anything new is chosen, and a firing of the net run in flight,
//! whoever launched it, lands first, and so does one that the run launched in a
//! net inside; one that the program launched there is not waited for. It is
//! **deterministic given the selectors**, which is what makes a sequential
//! run the thing to write a test or a replay against.
//!
//! [`Mode::Concurrent`] goes by **rounds** ([below](self#rounds)), each
//! taking the net's own turn as a **launch sweep**: it launches one
//! transition after another, for as long as any can launch, each transition
//! function on a thread of the run. Consuming the inputs synchronously in
//! the sweep is what resolves conflicts: a peer that wanted one of those
//! tokens is simply not enabled any more, and no lock is involved. Four
//! consequences are worth saying out loud:
//!
//! - **A sweep is the literature's maximal step**, the one [`Net::step`]
//!   launches: the transitions that may launch in it are those
//!   [firable](crate::TransitionStatus::firable) and able to launch when it
//!   starts, which share one [priority](crate::priority), and a launch never
//!   lets another into it.
//!   Each launch is the net's own choice among them, made as an unnamed
//!   `fire` makes it: its [selector](crate::NetBuilder::selector) if it has
//!   one, else its [`TieBreak`](crate::TieBreak), the round robin's cursor
//!   moving with each launch, asked afresh after each launch among those
//!   that can still launch at that priority, guards and priorities asked
//!   again, until none can. A transition of higher priority firable or in
//!   flight holds every lower one back, so nothing lower launches beside a
//!   higher firing. A net that sets no selector, no priority and the default
//!   tie-break launches in declaration order. A choice that cannot be made,
//!   a selector that declines included, stops the run as it does in
//!   sequential mode.
//! - **Which transition function comes home first is wall-clock order.** A
//!   round lands what has come home by then, net by net, a net before the
//!   nets inside it, each net's in the order launched, so the event log and
//!   the final token ids depend on how long the transition functions took. No
//!   more firings of a transition at a time than its
//!   [auto-concurrency](crate::TransitionBuilder::auto_concurrency), 1
//!   unless it says more: a transition with that many reserved, in flight
//!   or between tries is not enabled.
//! - **A run is judged by a thread limit**, one number for the whole call,
//!   the nets inside the net included ([below](self#nets-inside-the-net)):
//!   `threads` for [`Mode::ConcurrentWith`], in force in the net's tree
//!   from then on, and for the other modes the one in force there,
//!   16 on every machine where no call stated one ([`Net::threads`]). It counts every call on a thread in the tree: the
//!   functions in flight that the run takes over, and, on a net a scope
//!   lends, those of the nets around it, which wait while the scope lasts.
//!   Each call of a transition function on a thread uses
//!   `1 / per_thread` of it
//!   ([`TransitionBuilder::per_thread`](crate::TransitionBuilder::per_thread)),
//!   summed exactly, from the launch of its try until the run records how
//!   the try ended, its firing landed or failed or the try failed, and an
//!   abandoned function's until its return is told. An
//!   [inline](crate::TransitionBuilder::inline) transition function, which
//!   runs on the driver's thread as it launches, uses none.
//! - **An async function takes no thread**: its task goes to the
//!   [`Spawner`](crate::Spawner) of the net run, and the run lands it as any
//!   other. A run that comes to a wait an executor of the calling thread
//!   would be blocked by ends with [`DriverError::WaitWouldBlock`], leaving
//!   such firings in flight for [`Net::catch_up`].
//! - **A firing launches only when its transition function can start**. One
//!   whose share does not fit is *waiting for a thread*: it is firable,
//!   holds lower transitions back and is not offered, as one that waits for
//!   a free token; its tokens stay in their places and no limit counts.
//!   Where the system refuses a thread while a transition function of the
//!   tree is in flight, that is a wait too, in the whole tree, whether met
//!   before the run or in it, tried again once a call's share is given
//!   back ([`Net::thread_refused`]). With none in flight no landing can
//!   free one: the launch is refused before it takes anything, and the run
//!   stops
//!   ([`DriverError::ThreadUnavailable`]). A worker thread is reused once
//!   its transition function has returned and spawned only when none is
//!   free, so a call that never has more than two functions airborne spawns
//!   two at most; a transition function of a `per_thread` above 1 still has
//!   a thread of its own. A transition function that waits for another
//!   transition function to start needs a thread limit that lets both start.
//!   The workers are not joined: an idle one goes home when the call
//!   returns, and one running a transition function abandoned at its
//!   real-time limit when that function returns.
//!
//! # Rounds
//!
//! A concurrent run goes by rounds. A round is, in order:
//!
//! 1. the **first landing**: what has come home lands, what is out of time
//!    fails and every return of a function the engine abandoned is told,
//!    in the net and every net inside it, a passive place's included, a net
//!    before the nets inside it and each net's in the order launched, so
//!    that the round judges what it launches with the shares those give
//!    back;
//! 2. the **launch phase**: the tries due in the tree launch; then new
//!    firings, pass after pass over the net and the nets inside it, each
//!    judged on the marking the launches before it left, until a pass
//!    launches nothing. A timed transition launches once in it, as in a
//!    step. From the first new firing's launch to the last's nothing lands
//!    and nothing fails: an inline transition function runs as it launches
//!    and its result, or its failure, is found with the others', so what it
//!    puts out is not seen until the next round, and a net that can always
//!    fire makes one move a round;
//! 3. the **land phase**: what has come home lands and what is out of time
//!    fails, in the same order as in the first landing; then the tries due
//!    in the tree launch, so that a try waiting for a thread a landing gave
//!    back launches in this round. It waits for no transition function;
//! 4. for [`run_indefinitely`], the program's `each_round`. What it
//!    reserves, launches, lands and fails counts in the summary, and a
//!    firing it leaves in flight is the run's to land from the next round on.
//!    A failure it meets, of its own firing or the run's, ends the run before
//!    the next launch phase ([below](self#failure)).
//!
//! A landing judges once, as it begins, which transition functions have come
//! home, in the net and every net inside it: one that comes home while it goes
//! on, in whichever net, lands in the next.
//!
//! A round that launched or landed anything, or took input (its
//! `each_round` changed the net, or the signal woke the run), is followed by
//! the next at once; but a round of [`run`] whose only change was its first
//! landing is its last where nothing is in flight, nothing in the tree
//! reads external state and a round more would launch nothing, since that
//! round would find what this one found. Otherwise [`run`] ends, if nothing is in flight, and
//! else waits, blocked, for a transition function to come home, the first
//! firing in flight to run out of time or, on a clock that moves, the next
//! instant anything a round does is due or [`Limits::until`];
//! [`run_indefinitely`] waits for
//! those, or the signal's wake or stop. No wait is of a fixed time and none
//! polls. In [`Mode::Sequential`] a round of either run makes the first
//! landing, then launches the tries due in the tree, and then, with no
//! firing of the net in flight, is one firing,
//! launched and waited for until it has landed or failed, or its try has and
//! another follows; the fire that makes it lands first, as every fire does. In either mode the next try of an inline firing, due at
//! the instant its last failed, runs straight away, before any other. So the order of events follows the net's logic, not
//! the clock, but for which transition function comes home first, and a net
//! runs as fast as the machine lets it unless a [`run_indefinitely`] is
//! given a `pace`. A run on a net a scope lends reaches no net around it; one
//! given [`Limits::until`] moves the clock they share, where that stands still,
//! and ends at the first instant at which something is due around it.
//!
//! Readers overlap. Any number of firings in flight may read one token, and an
//! arc that takes passes over a token being read for the oldest free one. A
//! transition that fits only tokens being read is enabled and firable, and is
//! not offered: it cannot launch until a reader lands. Being firable it holds
//! lower transitions back, so a taker that must not be overtaken by readers is
//! given a higher priority; at one priority, among the transitions that can
//! launch the selector chooses who goes first, a reader again included.
//!
//! # Nets inside the net
//!
//! The nets inside the net, a token's nets and a subnet place's subnet, at
//! any depth, launch beside it. Each pass of a round's launch phase goes over
//! the whole tree, in which every net takes its round as its places'
//! [`Stepping`](crate::Stepping) rules order it, and each net's own turn in it
//! is a launch sweep of its own transitions, every launch its own choice, every
//! transition function within the call's one thread limit, and none landing
//! before the land phase. In a round a net gives the turn to launch to three
//! groups, in this order, and a later group launches only where the earlier
//! ones have launched nothing in that round:
//!
//! 1. the nets of the **inner-first** places, all of them;
//! 2. the **ring**: the net's own sweep and a round of every net of the
//!    take-turns places, each in every pass, from where the ring's cursor
//!    says;
//! 3. the nets of the **outer-first** places, all of them.
//!
//! The nets of **passive** places, and the nets a transition function holds,
//! are never stepped by the driver. A rule orders launches and makes no net
//! wait for a function that is running: after a slow one was launched in an
//! inner-first net, the net around launches in the next round, which begins
//! at once. An inline firing lands at the end of its round, so what it makes
//! possible inside still goes before the net around. A net whose work cannot
//! launch now, for want of a thread or because the net is held, has nothing
//! to launch, and a reservation is no launch.
//!
//! A firing in flight inside lands in the net that launched it, found by
//! the way down to it, each net on the way by its id, so two nets of one
//! name in one token are told apart; what each net on the way logged is
//! lifted into the net around it as it lands. A token whose nets have a
//! firing in flight is **busy** until every one has landed, in every way of
//! running, whoever launched the firing. An arc that
//! takes a number of tokens ([`TakeArc`](crate::TakeArc)) or reads
//! ([`ReadArc`](crate::ReadArc), [`SurveyArc`](crate::SurveyArc)) passes it
//! over, as if it were not in its place, so that a landing inside never
//! waits for a reader, and a transition that could only use busy tokens is
//! enabled and cannot launch for now. An arc that only passes its tokens on
//! takes it, where its transition has one try and does not wait for its
//! launch: the functions inside run on, and what they come to lands, or fails,
//! in the net where the token then is, once the firing that took it has ended
//! and an abandoned function of it has returned. A run waits for that, but one
//! that ends waits for no abandoned function, and leaves such a firing in
//! flight for the first call that lands once that has returned. A [`ResetArc`](crate::ResetArc) takes
//! every token of its place, as it is
//! drawn, so its transition cannot launch while any of them is busy, and
//! fires once they have all landed. A firable transition that waits so for
//! a token an arc of it needs free, a take, a reset, a read or a survey
//! alike, **holds that token's net still**: nothing new launches inside the
//! nets of the tokens its oldest binding would take or read, or a filter
//! over all of its reset arcs would be handed, at any depth, so that what is
//! in flight lands and the tokens come free. The hold is the
//! nets' own, worked out as the net around makes the first offer of an
//! unnamed `fire`, a `step` or a run's step, and again after its last
//! launch, unless it fails first, whoever drives them: a `fire` or a `step` asked of a
//! net held still is refused, and so is a run ([`NetHeld`]). The hold goes
//! on while the transition, its tokens free, waits for a thread, and while
//! it waits, on an arc that takes, for one of those tokens that a launched
//! firing reads or an abandoned function keeps. Once the transition has been offered to the
//! selector, chosen or not, is no longer firable, or waits only for firings
//! reserved, which only a launch or a cancel can end, or between tries, it
//! holds nothing and the nets go on, so a selector that never chooses it slows those nets but
//! never stops them for good; an outranked transition holds nothing. A pass that let go of a net it had
//! passed over is followed by another. A token a firing reads holds its nets
//! still the other way: they launch nothing until every reader has landed.
//! A subnet is held still while a firing of the net around it on one of its
//! ports is in flight, as in an unnamed [`fire`](Net::fire).
//!
//! Which transition function inside comes home first is therefore
//! wall-clock order too, within what the rules allow; only the sequential
//! driver promises an order. On a net whose firings do not compete, the
//! sequential and the concurrent drivers fire the same transitions and
//! leave the same marking.
//!
//! # The firing limit and the fuse
//!
//! [`Limits`] holds two caps, and both count **launches** (attempts,
//! including ones that go on to fail, inside inner nets as well as in the net
//! itself) rather than successes, as [`RunSummary::counts`]' `launched` does.
//! A firing reserved, waiting for its launch, is no launch, and neither is a
//! later try, its firing carrying on: neither cap counts or stops them.
//!
//! - [`stop_after_n_firings`](Limits::stop_after_n_firings) is a *limit*: the
//!   driver chooses nothing new, lands what is in flight, launches the tries
//!   due until none is due that can launch, and returns `Ok`, with
//!   [`quiesced`](RunSummary::quiesced) false to say that work may remain.
//!   Call again to continue; nothing resumes by itself, because everything
//!   that survives the call is in the net.
//! - [`error_after_n_firings`](Limits::error_after_n_firings) is a *fuse*:
//!   once spent, it blows only as the run is about to launch one firing
//!   more, in its net or a net inside it, the selector having chosen it,
//!   and the driver returns [`DriverError::TooManyFirings`] **before** that
//!   launch consumes anything, naming its transition and where its net is.
//!   It is the guard against a net that will not stop.
//!
//! Both are **per call**: each run counts its own launches alone, from none
//! (`rules/firing.md` 4). `Limits` is a plain `Copy` argument, so there is
//! no hidden state to carry a half-spent fuse from one run into the next. A
//! count kept across runs is the caller's to keep.
//!
//! ```
//! # use petritype::drivers::{self, Limits, Mode};
//! # use petritype::{Lent, NetBuilder, TakeArc};
//! # let mut b = NetBuilder::new();
//! # let inbox = b.place::<u32>("Inbox");
//! # let middle = b.place::<u32>("Middle");
//! # let out = b.place::<u32>("Out");
//! # b.seed(inbox, [1, 2, 3]);
//! # b.transition("Double", (TakeArc::new(inbox).named("inbox"),), (middle.named("middle"),), |n: Lent<u32>| (*n * 2,));
//! # b.transition("AddOne", (TakeArc::new(middle).named("middle"),), (out.named("out"),), |n: Lent<u32>| (*n + 1,));
//! # let mut net = b.build()?;
//! let limited = Limits {
//!     stop_after_n_firings: Some(2),
//!     ..Limits::default()
//! };
//! let first = drivers::run(&mut net, Mode::Sequential, limited)?;
//! assert!(!first.quiesced, "a limit ended the call, not the net");
//! assert_eq!(first.counts.landed, 2);
//!
//! // The net kept everything; a second call finishes the job.
//! let rest = drivers::run(&mut net, Mode::Sequential, Limits::default())?;
//! assert!(rest.quiesced);
//! assert_eq!(rest.counts.landed, 4);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! # Failure
//!
//! A firing fails when its transition function returns `Err`, panics, names
//! a place it may not write to or runs out of its real-time limit, when it
//! has not landed by its deadline on the net's clock, when an output cannot
//! land, or when it is cancelled.
//!
//! **While a run goes, a failure of any firing in its net or in a net
//! inside it, at any depth, ends the run**, a cancel excepted, whoever
//! launched the firing (the run, the program before or during the run, a
//! control) and whoever landed it (the run, or `each_round` by a wait, a
//! catch-up, a launch waited for or an inline transition function). The run
//! launches nothing once it has heard of the failure, lands what is in
//! flight ([below](self#nothing-is-left-in-flight)), and returns
//! [`DriverError::FiringFailed`] with the *first* failure told. A failure
//! told before the run started is not the run's. The net is consistent by
//! then, the firing's tokens back in their places, and the program has the
//! failure in the firing's [`Outcome`] too. A designer who expects a
//! failure catches it in the transition function and sends a token to a
//! place for it, so that the failure path is drawn.
//!
//! **A key that fails as a net a token carries changes ends the run the
//! same way** (`rules/nets-and-tokens.md` 12): a landing, a launch or the
//! program's `each_round` that changes such a net, at any depth, whose
//! token's key cannot be worked out again. The change stands, the token
//! rests without keys, and the run launches nothing more, lands what is in
//! flight and returns [`DriverError::KeyRefused`] with the first told, each
//! key told after it beside it.
//!
//! **A cancel ends no run**: the program's cancel of a reservation or of
//! firings in flight, a [`Command::Cancel`](crate::Command::Cancel), a
//! control's press that cancels, and the cancel an arc declares
//! ([`TakeArc::cancels_reserved`](crate::TakeArc::cancels_reserved)). The
//! firing is counted as failed and the run goes on, for a firing the run
//! launched too. A function a cancel abandons refuses the run's next launch
//! until it returns, as below.
//!
//! A summary counts every reservation, launch, landing and failure made in
//! the tree while the run goes on, whoever made it: a failure as it is
//! told, a cancelled firing included; a firing in flight when the run
//! started counts as landed or failed, not as launched by the run; and
//! what `each_round` made counts as the run's own does.
//!
//! A choice the net cannot make is not a failed firing: a priority that is
//! not a finite number, or a selector that declines or names a transition it
//! was not offered ([`SelectionFailed`]), fires nothing, and the run stops with
//! [`DriverError::SelectionFailed`]. Nor is a launch refused for want of a
//! thread ([`DriverError::ThreadUnavailable`]), or because a function the
//! engine abandoned has not returned, in the net or in a net inside it,
//! which ends a run that would launch there
//! ([`DriverError::FunctionStillRunning`]), but for one whose transition is
//! switched off when its firing fails, whose return the run waits for, on
//! a clock that moves until [`Limits::until`] at the latest; nor
//! a run of a net held still, refused as it starts ([`DriverError::NetHeld`]).
//!
//! The driver emits no events of its own. Everything an observer sees comes
//! from the net: one [`Failed`](crate::Event::Failed) per failed firing.
//!
//! # Nothing is left in flight
//!
//! A driver never returns while a firing it launched or took over is
//! airborne, not even on the way out of an error, but for one it cannot wait
//! for: [`DriverError::WaitWouldBlock`] leaves in flight the async firings
//! whose executor the wait would block. Once it has decided to
//! stop, it stops *launching* and then waits for every such firing to land
//! or reach its own real-time limit, which fails it, landing each one in
//! whichever net inside it launched it (each failure is logged, and those
//! of its own are counted in the summary's [`counts`](RunSummary::counts),
//! but the error that is returned stays the first one). `net.in_flight()`
//! is empty whenever one of these functions returns, but for that and for a
//! run refused as it starts, and so is the `in_flight()` of every net inside
//! it the driver launched in.
//!
//! That holds for a panic too. A panic of the net's own code on the
//! driver's thread, a guard, a priority, a selector or `Clone` met in a
//! launch or a landing, in the net or in a net inside it,
//! or the `each_round` of [`run_indefinitely`], stops the launching as an
//! error does: the concurrent driver waits for every firing airborne and
//! lands it, and the panic goes on to the caller after that, with what
//! each net inside had logged lifted into the net around it. A transition
//! function's own panic is a failure, never a panic of the driver
//! ([`Panicked`](crate::Panicked)).

use std::any::Any;
use std::collections::HashMap;
use std::num::NonZeroUsize;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::thread;
use std::time::Duration;

use crate::clock::{LandingBegan, RealTime, SharedClock, SystemTime, whole_milliseconds_up};
use crate::deep::{Along, Level, Turn, Way};
use crate::error::{
    FiringFailed, FunctionStillRunning, KeyRefused, NetError, NetHeld, NoSpawner, PathStep,
    SelectionFailed, StepError, ThreadUnavailable, WaitWouldBlock,
};
use crate::firing::{
    Done, Firing, FunctionWatch, Job, More, Outcome, Ping, Seat, Seats, Unseated, Went,
};
use crate::ids::{FiringId, NetId, TransitionId};
use crate::nested::{Member, RingCursor};
use crate::net::Net;
use crate::observe::{FailureListener, Heard, resume};
use crate::thread_limit::ThreadLimit;
use crate::transition::{Counts, FlightMark};
use crate::why_ended::{EndReason, WaitedFor, WhyEnded};

/// How a driver fires: one at a time through the selector, or every enabled
/// transition launched at once, each launch chosen by the selector.
///
/// The default is [`Sequential`](Mode::Sequential), which is the
/// reproducible one.
///
/// ```
/// use std::num::NonZeroUsize;
///
/// use petritype::drivers::{self, Limits, Mode};
/// use petritype::{Lent, NetBuilder, TakeArc};
///
/// let mut b = NetBuilder::new();
/// let inbox = b.place::<u32>("Inbox");
/// let out = b.place::<u32>("Out");
/// b.seed(inbox, [1, 2]);
/// b.transition("Double", (TakeArc::new(inbox).named("inbox"),), (out.named("out"),), |n: Lent<u32>| (*n * 2,));
/// b.transition("Triple", (TakeArc::new(inbox).named("inbox"),), (out.named("out"),), |n: Lent<u32>| (*n * 3,));
/// let mut net = b.build()?;
///
/// // One thread: the transition functions run one at a time, off the
/// // driver's thread, each launched once the one before has come home.
/// let one = Mode::ConcurrentWith { threads: NonZeroUsize::MIN };
/// let summary = drivers::run(&mut net, one, Limits::default())?;
/// assert_eq!(summary.counts.landed, 2);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mode {
    /// An unnamed [`Net::fire`], waited for, in a loop: one firing at a
    /// time, in the net or in
    /// one of its inner nets, in the order the
    /// [`Stepping`](crate::Stepping) rules give; the net's own turn is its
    /// [selector](crate::NetBuilder::selector)'s choice, fired to completion before the
    /// loop asks again. Deterministic given the selectors. It states no
    /// thread limit: it is judged by the one in force in the net's tree
    /// ([`Net::threads`]), against which the firings in flight it takes over
    /// count too.
    #[default]
    Sequential,
    /// Launch everything that can launch, one launch after another, each
    /// the net's own choice as a step would make it among what still can,
    /// and run each transition function on a thread of the run, unless its
    /// transition is inline, within the thread limit in force in the net's
    /// tree ([`Net::threads`]), which it states none of. A function that
    /// cannot start for want of a thread is not launched. The run goes by [rounds](self#rounds), and which
    /// function comes home first is wall-clock order. The nets inside the
    /// net, at any depth, launch beside it in the same way, within the same
    /// limit, as the [`Stepping`](crate::Stepping) rules let them go;
    /// see [the module docs](self#nets-inside-the-net).
    Concurrent,
    /// [`Concurrent`](Mode::Concurrent), stating a thread limit of
    /// `threads` threads, in force in the net's tree from then on: for a
    /// program that runs several nets side by side, or that wants another
    /// number than the one in force. With one thread the transition
    /// functions run one at a time, off the driver's thread. The limit is
    /// for every transition function in the tree, each using `1 /
    /// per_thread` of it
    /// ([`TransitionBuilder::per_thread`](crate::TransitionBuilder::per_thread)).
    ConcurrentWith {
        /// The thread limit the run states.
        threads: NonZeroUsize,
    },
}

/// Limits on one call of [`run`]. Both count launches, not successes.
///
/// `Default` is no limit at all: run until the net quiesces. See the
/// [module docs](self#the-firing-limit-and-the-fuse) for why a limit is per call
/// rather than per net.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Limits {
    /// The limit: stop launching once this many firings have been attempted in
    /// this call, and return `Ok` with [`RunSummary::quiesced`] false. A
    /// reservation is not counted.
    ///
    /// The net keeps whatever is left, so calling [`run`] again continues
    /// from exactly here. The cap is on *launches*, and a later try is its
    /// firing carrying on, not a new one (`rules/firing.md` 27): in either
    /// mode the firings in flight are waited for and landed, and each try due
    /// in the net and the nets inside it launches, until none is due that can
    /// launch, before the call returns. One due later is left between tries,
    /// as is one held up, by its transition's switch say; one that fails its
    /// last try ends the call with that failure.
    pub stop_after_n_firings: Option<u64>,
    /// The fuse: once this many firings have been launched in this call, the
    /// next launch, in the net or a net inside it, is
    /// [`DriverError::TooManyFirings`] instead, raised once the selector
    /// has chosen it and before it consumes anything. A reservation is
    /// neither counted nor stopped, and nothing else blows it: a transition
    /// that waits for a free token or a thread, is outranked, is held still
    /// or is not due never launches.
    ///
    /// `Some(0)` trips at the first firing the run is about to launch. A
    /// net that quiesces at exactly the limit does not trip at all, because
    /// nothing was about to launch past it.
    pub error_after_n_firings: Option<u64>,
    /// An instant on the net's clock to run to, rounded up to a whole
    /// millisecond as the run begins. On a clock that stands
    /// still, whenever the net is at rest and something is due at or before
    /// it ([`Net::next_due`]), the run advances the clock there and goes
    /// on; when nothing more is, it advances the clock to `until` and ends.
    /// It launches a try due in a passive place's net on the way, as any
    /// other, and fails a firing between tries there at its deadline; but
    /// what it cannot bring about it cannot advance past
    /// ([`Net::advance`]), and it ends there. Nor does it advance the clock
    /// while a firing is in flight that it could not land, in a net whose
    /// token an abandoned function keeps, or a loan the program has not
    /// dropped: it ends where the clock stands. On a clock that moves, at
    /// rest before `until` it sleeps until the next thing due, rechecks and
    /// the tries and deadlines of firings between tries in a passive
    /// place's nets included, or `until`, not ending sooner for want of
    /// anything to do. There it launches nothing once `until` has passed, a
    /// try due included: the round that begins once the clock reads `until`
    /// is its last, whatever is in flight, and does what a round does at
    /// any wake, landing what has come home, failing what is out of time
    /// and launching the tries due and what else can launch, but for what
    /// came due after `until`. Where `until` passes while a firing holds the
    /// run, a sequential run's own, an inline one or one inside, or where
    /// one in flight as it passed has returned before that round launches,
    /// there is no such round. The run then lands
    /// what is in flight, waiting for the return of no function the engine
    /// abandoned.
    ///
    /// Asked of a net inside another, which a scope lends
    /// ([`Net::nested_scope`], [`Net::subnet_scope`]), on a clock that stands
    /// still, the run moves the clock of the whole tree in the same way. It
    /// does nothing in the nets around its own, so it never moves the clock
    /// past an instant at which something is due there, a timed transition, a
    /// recheck, a try or a deadline, and it moves none while a firing is in
    /// flight there: it ends at the first. Nor does it move the clock past the
    /// horizon that the outermost net sets
    /// ([`HorizonForRunsInside`](crate::HorizonForRunsInside)), to any instant
    /// unless it says otherwise. What is due around it then waits
    /// for a call on that net once the scope has ended, and the summary names
    /// it, with every firing in flight there as the run ends
    /// ([`RunSummary::waits_for`]).
    ///
    /// On either clock, a run that ends at `until`, or short of it on a
    /// clock that stands still, with something due by then that did not
    /// launch says it waits for the clock, for the first such thing, its
    /// instant at or before the clock's reading, beside a reservation where
    /// one is ([`RunSummary::waiting`]): a timed transition outranked,
    /// waiting for a free token or a thread, or in a net no step enters, a
    /// try that waits, as in a net held still, or anything an abandoned
    /// function that still runs holds up; on a clock that moves also what a
    /// round more would launch, and though
    /// [`stop_after_n_firings`](Limits::stop_after_n_firings) is spent. With
    /// nothing left due there, a run on a clock that moves ends as a limit
    /// ends it where a round more
    /// would launch or reserve something, counting priority, the order
    /// timed transitions came due, a hold the next step of the net around
    /// would end and a try due then in any net of the tree, a passive
    /// place's included, and else is at rest; a choice such a round could
    /// not make, a priority
    /// that is not a finite number or a timing that fails, ends the run
    /// with it ([`DriverError::SelectionFailed`]), and a guard, filter or
    /// priority that panics there panics.
    ///
    /// A run that ends for another reason leaves the clock where it got to.
    /// An instant before the clock's reading is refused
    /// ([`DriverError::BeforeNow`]), and so is one after the last a clock
    /// keeps ([`DriverError::PastLastInstant`]).
    ///
    /// Without it, a run of a net that waits for the clock
    /// ([`Waiting::Clock`](crate::Waiting::Clock)) ends there on a clock
    /// that stands still, and on one that moves sleeps until the next
    /// thing due and goes on: a net with a cadence then needs another limit.
    pub until: Option<SystemTime>,
}

/// What one call of [`run`] or [`run_indefinitely`] did.
///
/// [`counts`](RunSummary::counts) are for **this call**: the firings the
/// driver launched, landed and failed, in the net and in the nets inside it.
/// `Default` is the zero summary of a call that did nothing and found
/// nothing to do.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RunSummary {
    /// True: there was nothing left to fire when the call returned, and
    /// nothing that it waited for: [`EndReason::AtRest`] is among the
    /// [`reasons`](RunSummary::reasons). The net
    /// is quiescent, inner nets included ([`Net::is_quiescent_deep`]); a
    /// firing reserved, waiting for its launch, makes it false, which
    /// [`waiting`](RunSummary::waiting) says.
    ///
    /// False: a limit or, for [`run_indefinitely`], the signal's stop ended the
    /// call, and work may remain; or the call went as far as it could, and
    /// a transition is enabled whose every token is in use, which
    /// [`waiting`](RunSummary::waiting) says; or, for a run on a net inside
    /// another, what it would launch waits for a thread that a firing of a
    /// net around it has, which [`waiting`](RunSummary::waiting) says too: run
    /// it again once that firing has landed; or a firing is in flight in a
    /// net whose token an abandoned function keeps, or a loan the program has
    /// not dropped, which [`waiting`](RunSummary::waiting) says too: the first
    /// call that lands once that is over lands it.
    ///
    /// Note the asymmetry: a call capped by
    /// [`stop_after_n_firings`](Limits::stop_after_n_firings) reports false
    /// even if the net happens to have nothing left, because the driver
    /// stopped before it could find out, and so does one that was stopped. The
    /// summary carried by a [`DriverError`] is always false.
    pub quiesced: bool,
    /// The firings this call reserved, launched, landed and failed, in the
    /// net and in the nets inside it: a firing that does not wait for its
    /// launch is reserved and launched at once, and one that does is
    /// reserved and left so. Failed is every firing that failed in the tree
    /// while the call went, whoever ended it, a cancelled one included (the
    /// cancel an arc's landing makes too), each one an
    /// [`Event::Failed`](crate::Event::Failed) in the log of the net it was
    /// in. The driver lands all it launched before it returns, so none is
    /// in flight; what it reserved stays so ([`Counts::unended`]). A firing
    /// in flight when the call started counts as landed or failed, and not
    /// as launched. What `each_round` reserves, launches and lands counts
    /// too, in the net and in every net inside it that is there both before
    /// and after the call, and so does the landing of a firing it launched
    /// that the run lands: the four counts say everything that happened
    /// while the run went on, whoever made it.
    pub counts: Counts,
    /// What the call ended waiting for, short of quiescence with nothing of
    /// its own in flight and nothing left it could launch
    /// ([`Waiting`](crate::Waiting)): a firing reserved
    /// waits for its launch, which a run does not make; the net
    /// waits for the clock; a firing between tries waits for its transition
    /// to be switched on; a transition is enabled, and every token it fits
    /// is in use by a firing the call did not launch; a net a firing
    /// holds still has something enabled; or, for a run on a net inside
    /// another, what it would launch waits for a thread that a firing of a
    /// net around it has; or, with none of these, a net a token carries has a
    /// firing in flight that cannot land while an abandoned function, or a
    /// loan not yet dropped, keeps the token
    /// ([`Held`](crate::Waiting::Held)), which [`Net::waiting`] does not say.
    /// A run given [`Limits::until`]
    /// that ended there with something due by then that did not launch
    /// waits for the clock, for that, beside a reservation
    /// where there is one, on either clock: also where that is in a net around
    /// the run's, whose name [`words`](crate::Waiting::words) then give, its
    /// path empty. `None` otherwise: the call
    /// quiesced, a limit, the fuse or the signal's stop ended it, or it failed.
    /// A summary carried by
    /// a [`DriverError`] has none.
    ///
    /// It is one answer. [`waits_for`](RunSummary::waits_for) names everything.
    pub waiting: Option<crate::Waiting>,
    /// The primary reason why the call ended: the first of
    /// [`reasons`](RunSummary::reasons). `None` in a summary carried by a
    /// [`DriverError`], whose error is why.
    pub ended_because: Option<EndReason>,
    /// Every reason that the call knows to hold (`rules/firing.md` 36), in the
    /// order of [`EndReason`], the primary first.
    pub reasons: Vec<EndReason>,
    /// Everything that the call waits for, each with what holds it back: empty
    /// unless [`EndReason::Waiting`] is among the reasons. What has an instant
    /// comes first, the earliest first; at one instant net by net, from the
    /// outermost net down, a net with all that is inside it before the next;
    /// in one net as a refused [`advance`](Net::advance) has it. Then what has
    /// none, net by net: that the net is held, then by transition as declared
    /// and by firing id.
    ///
    /// What is due later than the clock's reading is named only by a call given
    /// no [`until`](Limits::until). A call that ended at its limit on launches,
    /// or was stopped, names what it knows without asking a function, which
    /// leaves out what rests on whether a transition is enabled, such as one
    /// that waits for a token in use.
    ///
    /// A run asked of a net that a scope lends does nothing in the nets around.
    /// Where one that was given an instant ends at something due or in flight
    /// there, it names that, held back by
    /// [`NotFiredHere::Around`](crate::NotFiredHere::Around), and not what a
    /// transition there may wait for besides.
    pub waits_for: Vec<WaitedFor>,
}

/// A run that ended badly: the fuse blew, a firing failed, or a net could
/// not choose what to fire.
///
/// Each carries the [`RunSummary`] of the interrupted call, because
/// what the run managed to do before it stopped is exactly as interesting as
/// why it stopped; boxed, so that the error stays small. Only
/// [`WaitWouldBlock`](DriverError::WaitWouldBlock) leaves in flight a firing
/// the run launched or took over.
///
/// # Names and ids
///
/// A driver error escapes the scope the net lives in even more readily than
/// the rest: `drivers::run(&mut net, ..)?` in `main` prints the message and
/// exits the process, and by then `TransitionId(2)` says nothing to the
/// person reading the log. So the transition is named as well as numbered:
/// here in [`TooManyFirings`](DriverError::TooManyFirings), and inside the
/// [`FiringFailed`] that [`FiringFailed`](DriverError::FiringFailed) carries.
/// The ids stay as the fields a program matches on.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum DriverError {
    /// [`error_after_n_firings`](Limits::error_after_n_firings) was spent and
    /// the run was about to launch one firing more, in its net or a net
    /// inside it, which the selector had chosen: the error names its
    /// transition and where its net is.
    ///
    /// Raised *before* that launch consumes anything, so the named transition
    /// did not fire and the marking still holds its inputs. The net is
    /// otherwise exactly as the firings that did happen left it. A
    /// transition that waits for a free token or a thread, is outranked, is
    /// held still or is not due, and a firing reserved, blow no fuse.
    #[error(
        "error_after_n_firings={limit} spent after {} firing{}, and transition {name:?} \
         ({transition:?}){within} was about to launch",
        .summary.counts.launched,
        if .summary.counts.launched == 1 { "" } else { "s" }
    )]
    TooManyFirings {
        /// The limit that was set.
        limit: u64,
        /// The transition that was about to be launched, and was not.
        transition: TransitionId,
        /// That transition's name, for the message; the id is the field to
        /// match on.
        name: String,
        /// The way down from the net run to the transition's net, as
        /// [`FiringFailed::path`] names it; empty for the net run's own.
        path: Vec<PathStep>,
        /// Where that net is, for the message, as what a net waits for says
        /// it ([`Waiting::words`](crate::Waiting::words)): ` (in the net of
        /// the subnet place "Till")`; empty for the net run's own.
        within: String,
        /// What the interrupted call had done by then.
        summary: Box<RunSummary>,
    },
    /// A firing in the net or in a net inside it failed while the run went,
    /// which stops the run; a cancel stops none.
    ///
    /// The first failure told, even in [`Mode::Concurrent`] where firings
    /// that were already airborne are landed on the way out and may fail
    /// too; [`summary`](DriverError::FiringFailed::summary) counts those of
    /// the run and of `each_round`.
    #[error("the run stopped on a failed firing: {error}")]
    FiringFailed {
        /// What the interrupted call had done by then.
        summary: Box<RunSummary>,
        /// The failure itself, which names the transition and the error the
        /// transition function produced; boxed to keep every `Result` with
        /// a `DriverError` small.
        #[source]
        error: Box<FiringFailed>,
    },
    /// A net whose turn it was could not choose what to fire, or work out
    /// after its last launch what it holds still: a priority
    /// that is not a finite number, a timing that failed, or a selector that
    /// declined or answered with a transition it was not offered. See
    /// [`SelectionFailed`].
    ///
    /// The run stops launching, and in [`Mode::Concurrent`] the firings
    /// already airborne are landed first. Nothing of the failed choice is in the marking, the log or
    /// [`counts`](RunSummary::counts); what launched before it is.
    #[error("the run stopped on a choice it could not make: {error}")]
    SelectionFailed {
        /// What the interrupted call had done by then.
        summary: Box<RunSummary>,
        /// The choice, which says why and in which net.
        #[source]
        error: SelectionFailed,
    },
    /// The net launches nothing while a function the engine abandoned
    /// has not returned: the run launched nothing more, and
    /// waited for the firings already in flight. See
    /// [`FunctionStillRunning`].
    #[error("the run stopped: {error}")]
    FunctionStillRunning {
        /// What the interrupted call had done by then.
        summary: Box<RunSummary>,
        /// Which function has not returned.
        #[source]
        error: FunctionStillRunning,
    },
    /// No thread could be had for a transition function that is not inline,
    /// so it did not launch: the run launched nothing more, and waited for
    /// the firings already in flight. See [`ThreadUnavailable`].
    #[error("the run stopped: {error}")]
    ThreadUnavailable {
        /// What the interrupted call had done by then.
        summary: Box<RunSummary>,
        /// Which transition, and what the system said.
        #[source]
        error: ThreadUnavailable,
    },
    /// No executor would take the task of an async function, so it did not
    /// launch, or its try did not: the run launched nothing more, and
    /// waited for the firings already in flight. See [`NoSpawner`].
    #[error("the run stopped: {error}")]
    NoSpawner {
        /// What the interrupted call had done by then.
        summary: Box<RunSummary>,
        /// Which transition, and why.
        #[source]
        error: NoSpawner,
    },
    /// The run came to a wait for an async function whose executor runs
    /// tasks only on the calling thread, which the wait would block: it
    /// launched nothing more, landed what had come home, and left the
    /// firings it could not wait for in flight, for
    /// [`Net::catch_up`](crate::Net::catch_up) to land once the executor
    /// has run them. See [`WaitWouldBlock`].
    #[error("the run stopped: {error}")]
    WaitWouldBlock {
        /// What the interrupted call had done by then.
        summary: Box<RunSummary>,
        /// The firing it would have waited for.
        #[source]
        error: WaitWouldBlock,
    },
    /// [`Limits::until`] is before the clock's reading: the run is refused
    /// as it starts, and launched nothing.
    #[error(
        "the run was refused: it was asked to run until {}, and the clock reads {} already",
        crate::clock::written(whole_milliseconds_up(*.until)),
        crate::clock::written(*.now)
    )]
    BeforeNow {
        /// The instant asked, as it was given; the message has it rounded up to a
        /// whole millisecond, which the run is judged by.
        until: SystemTime,
        /// The clock's reading.
        now: SystemTime,
        /// What the call had done: nothing.
        summary: Box<RunSummary>,
    },
    /// [`Limits::until`] is after 9999-12-31T23:59:59.999Z, the last
    /// instant a clock keeps ([`NetError::PastLastInstant`]): the run is
    /// refused as it starts, and launched nothing.
    #[error(
        "the run was refused: it was asked to run until {}, and a clock reads \
         9999-12-31T23:59:59.999Z at the latest",
        crate::clock::written(whole_milliseconds_up(*.until))
    )]
    PastLastInstant {
        /// The instant asked, as it was given; the message has it rounded up to a
        /// whole millisecond, which the run is judged by.
        until: SystemTime,
        /// What the call had done: nothing.
        summary: Box<RunSummary>,
    },
    /// The net is held still, and a run asked of it is refused as it
    /// starts: it launched nothing. See [`NetHeld`].
    #[error("the run was refused: {error}")]
    NetHeld {
        /// What the call had done: nothing.
        summary: Box<RunSummary>,
        /// Which transition of which net around holds it.
        #[source]
        error: NetHeld,
    },
    /// A key of a token in the net or in a net inside it, at any depth,
    /// could not be worked out again as a net the token carries changed,
    /// by a landing, a launch or the program's `each_round`
    /// (`rules/nets-and-tokens.md` 12): the change stands and the token
    /// rests without keys. It stops the run as a failed firing does: it
    /// launched nothing more, and landed what was in flight.
    ///
    /// The first such failure told, the way down to its place's net named
    /// from the net run, each told after it beside it
    /// ([`KeyRefused::also`]).
    #[error("the run stopped on a key that failed: {error}")]
    KeyRefused {
        /// What the interrupted call had done by then.
        summary: Box<RunSummary>,
        /// The key, its place and its token, and what its function did.
        #[source]
        error: Box<KeyRefused>,
    },
}

/// Drives a net until it has nothing left to fire, or until a limit stops it.
///
/// The workhorse: it subsumes Python petritype's `execute_graph`,
/// `Runner.run` and `run_to_completion`, which differed only in their limits
/// and their return type. `mode` picks the loop and `limits` says when to
/// give up; a failure in the net or in a net inside it stops the run, a
/// cancel excepted. See the [module docs](self).
///
/// A returned [`RunSummary`] with [`quiesced`](RunSummary::quiesced) true is
/// the net's own finish line: nothing is enabled and nothing is in flight,
/// in the net or in the inner nets its tokens carry.
/// False means that a limit ended the call and another call continues it, or
/// that it waits for something: [`ended_because`](RunSummary::ended_because)
/// says which, [`reasons`](RunSummary::reasons) tells every reason, and
/// [`waits_for`](RunSummary::waits_for) names everything it waits for.
///
/// ```
/// use petritype::drivers::{self, Limits, Mode};
/// use petritype::{Lent, NetBuilder, TakeArc};
///
/// let mut b = NetBuilder::new();
/// let left = b.place::<u32>("Left");
/// let right = b.place::<u32>("Right");
/// let out = b.place::<u32>("Out");
/// b.seed(left, [1]);
/// b.seed(right, [10]);
/// b.transition("Double", (TakeArc::new(left).named("left"),), (out.named("out"),), |n: Lent<u32>| (*n * 2,));
/// b.transition("Halve", (TakeArc::new(right).named("right"),), (out.named("out"),), |n: Lent<u32>| (*n / 2,));
/// let mut net = b.build()?;
///
/// // Two independent transitions, so both transition functions run at once,
/// // each on a worker thread. Which token lands first is wall-clock order.
/// let summary = drivers::run(&mut net, Mode::Concurrent, Limits::default())?;
/// assert!(summary.quiesced);
/// assert_eq!(summary.counts.landed, 2);
/// assert!(net.in_flight().is_empty(), "a driver never returns mid-flight");
/// assert_eq!(net.count(out.id()), 2);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
///
/// # Errors
///
/// [`DriverError::TooManyFirings`] when the fuse is spent and the run is
/// about to launch one firing more, [`DriverError::FiringFailed`] when a
/// firing fails,
/// [`DriverError::SelectionFailed`] when a net whose turn it was could not
/// choose, and [`DriverError::FunctionStillRunning`] and
/// [`DriverError::ThreadUnavailable`] when it could not launch. Each carries
/// a [`RunSummary`] of what the call managed first, and each leaves the net
/// consistent with nothing of the run's in flight.
/// [`DriverError::NoSpawner`] and [`DriverError::WaitWouldBlock`] end a
/// run with an async function no executor takes, and one that would block
/// an executor of the calling thread, whose firing it leaves in flight.
/// [`DriverError::NetHeld`] refuses a run of a net held still as it starts.
/// Each other firing that failed in the net's tree while the run went is told
/// by [`failed_beside_call_error`](Net::failed_beside_call_error), after a
/// panic too.
///
/// # Panics
///
/// Not for a panicking transition function, which fails its firing like any
/// other failure, so a worker thread never dies of one. A panic of the
/// net's own code on the driver's thread (a guard, a priority, a selector,
/// a key function, a token's or a parameter's `Clone`,
/// [`Nested::nets_mut`](crate::Nested::nets_mut)), in the net or in a net
/// inside it, goes on to the caller once every firing airborne has landed
/// (see [the module docs](self#nothing-is-left-in-flight)).
pub fn run(net: &mut Net, mode: Mode, limits: Limits) -> Result<RunSummary, DriverError> {
    net.failed_beside.clear();
    refuse_while_held(net)?;
    // Rounded once, here: the whole run goes by a whole millisecond. An error
    // keeps the instant as given.
    let given = limits.until;
    let limits = Limits {
        until: given.map(whole_milliseconds_up),
        ..limits
    };
    if let (Some(given), Some(until)) = (given, limits.until) {
        let now = net.now();
        if until < now {
            return Err(DriverError::BeforeNow {
                until: given,
                now,
                summary: Box::default(),
            });
        }
        if until > crate::clock::last_instant() {
            return Err(DriverError::PastLastInstant {
                until: given,
                summary: Box::default(),
            });
        }
    }
    let mut tally = Tally::default();
    match mode {
        Mode::Sequential => run_sequential(net, limits, &mut tally),
        Mode::Concurrent => run_concurrent(net, limits, &mut tally, None),
        Mode::ConcurrentWith { threads } => run_concurrent(net, limits, &mut tally, Some(threads)),
    }
}

/// Drives a net by rounds until its [`RunSignal`] is stopped: the real-time
/// regime.
///
/// The difference from [`run`] is the whole point: this loop **never returns
/// because nothing is enabled**. A round that changes nothing means the net
/// is waiting (for input from outside), not that it is finished, and the run
/// then waits, blocked, until a transition function comes home, the signal
/// wakes it, the first firing in flight runs out of time or the signal is
/// stopped. The run ends at the start of the first round after
/// [`RunSignal::stop`], once what is in flight has landed, and says so
/// ([`EndReason::Stopped`]) with what it knows that it waits for: it asks no
/// function, and does not say whether the net is at rest.
///
/// A round ([the module docs](self#rounds)) lands what has come home,
/// launches, lands again and then calls `each_round`; in
/// [`Mode::Sequential`] it launches the tries due, and then, with no firing
/// of the net in flight, makes one unnamed [`fire`](Net::fire), waited for,
/// as a round of [`run`] does. A round
/// that launched or landed anything, or took input, is followed by the next
/// at once, unless `pace` asks for a least time from the start of one round
/// to the start of the next. With no pace, a net that can
/// always fire runs as fast as the machine lets it. A pace slows the rounds
/// and never changes their order, a stop ends its wait, and a zero pace is
/// no pace, as every round meets it. A pace too long for the clock to reach
/// its end, such as [`Duration::MAX`], is waited out until the stop.
///
/// There are no [`Limits`]: an indefinite run has no natural firing budget,
/// and the caller already holds the signal. A failure in the tree ends it
/// as it ends [`run`] ([the module docs](self#failure)), once what is in
/// flight has landed.
///
/// # `each_round`, and the signal
///
/// `each_round(&mut Net)` is called once before the first round and once at
/// the end of every round, after its landings, and it is the only hook this
/// loop has. Drain your own channel in it, apply commands, draw, top up a
/// source place, whatever the caller's side of the loop is. An inbox of the
/// crate's would have done less: a closure is strictly more general, and it
/// keeps the driver channel-agnostic, the channels between a UI thread and
/// the driver being the caller's concern. The net is the single writer
/// either way, since `each_round` is called by this loop and holds the same
/// `&mut Net`. What `each_round` reserves, launches, lands and fails
/// counts in the summary, and a firing it leaves in flight is the run's to
/// land from the next round on, as one in flight when the run started is.
/// A failure `each_round` meets ends the run as any other does, a cancel
/// excepted, whether the firing was the run's or its own, waited for,
/// caught up or inline: the run launches nothing more.
///
/// A round took input when `each_round` changed the net, which moves its
/// [`state_counter`](Net::state_counter), or the signal woke the run during
/// it. [`RunSignal::wake`] is for input sent from another thread, once it
/// is sent: it wakes a run that waits, and makes the next round come at
/// once, whose `each_round` takes what was sent.
///
/// ```
/// use petritype::drivers::{self, Mode, RunSignal};
/// use petritype::{Lent, NetBuilder, TakeArc};
///
/// let mut b = NetBuilder::new();
/// let inbox = b.place::<u32>("Inbox");
/// let out = b.place::<u32>("Out");
/// b.port(inbox);
/// b.transition("Double", (TakeArc::new(inbox).named("inbox"),), (out.named("out"),), |n: Lent<u32>| (*n * 2,));
/// let mut net = b.build()?;
///
/// // The caller's own end condition, written into `each_round`: feed the net
/// // three tokens, one a round, then stop.
/// let signal = RunSignal::new();
/// let mut sent = 0_u32;
/// let summary = drivers::run_indefinitely(&mut net, Mode::Sequential, None, &signal, |net| {
///     if sent < 3 {
///         net.put(inbox, sent);
///         sent += 1;
///     } else if net.enabled().is_empty() {
///         signal.stop();
///     }
/// })?;
/// assert_eq!(summary.counts.landed, 3);
/// assert_eq!(summary.reasons, [petritype::EndReason::Stopped]);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
///
/// # Errors
///
/// As for [`run`], but for [`DriverError::TooManyFirings`]: the fuse has
/// no place here.
///
/// # Panics
///
/// Not for a panicking function, as for [`run`]. A panic of `each_round`,
/// or of the net's own code on the driver's thread, goes on to the caller
/// as for [`run`], in [`Mode::Concurrent`] once every firing airborne has
/// landed.
pub fn run_indefinitely<F>(
    net: &mut Net,
    mode: Mode,
    pace: Option<Duration>,
    signal: &RunSignal,
    each_round: F,
) -> Result<RunSummary, DriverError>
where
    F: FnMut(&mut Net),
{
    net.failed_beside.clear();
    refuse_while_held(net)?;
    let mut tally = Tally::default();
    let mut program = Program {
        signal,
        pace: pace.filter(|pace| !pace.is_zero()),
        each_round,
    };
    match mode {
        Mode::Sequential => endless_steps(net, &mut program, &mut tally),
        Mode::Concurrent => endless_concurrent(net, &mut program, &mut tally, None),
        Mode::ConcurrentWith { threads } => {
            endless_concurrent(net, &mut program, &mut tally, Some(threads))
        }
    }
}

/// Refuses a run of a net held still, as it starts.
fn refuse_while_held(net: &Net) -> Result<(), DriverError> {
    net.refuse_while_held()
        .map_err(|error| DriverError::NetHeld {
            summary: Box::default(),
            error,
        })
}

/// How a program wakes a [`run_indefinitely`] that waits, and stops it,
/// from any thread.
///
/// [`wake`](RunSignal::wake) it once input has been sent to the run from
/// another thread: a run that waits wakes, and the next round, whose
/// `each_round` takes the input, comes at once. Input `each_round` puts in
/// itself needs no wake: a round whose `each_round` changed the net is
/// followed by the next at once. [`stop`](RunSignal::stop) it to end the
/// run: a run that waits, or waits out its pace, wakes, and the run ends at
/// the start of its next round, once what is in flight has landed. Clones
/// are the same signal; one signal may serve several runs, and once stopped
/// it stays stopped.
///
/// ```
/// use std::sync::mpsc;
/// use std::thread;
///
/// use petritype::drivers::{self, Mode, RunSignal};
/// use petritype::{Command, Lent, NetBuilder, TakeArc};
///
/// let mut b = NetBuilder::new();
/// let inbox = b.place::<u32>("Inbox");
/// let out = b.place::<u32>("Out");
/// b.port(inbox);
/// b.transition("Double", (TakeArc::new(inbox).named("inbox"),), (out.named("out"),), |n: Lent<u32>| (*n * 2,));
/// let mut net = b.build()?;
///
/// // Another thread sends three commands, waking the run after each.
/// let (to_net, commands) = mpsc::channel();
/// let signal = RunSignal::new();
/// let wakes = signal.clone();
/// let sender = thread::spawn(move || {
///     for n in 1..=3 {
///         to_net.send(Command::put(inbox, n)).expect("the run listens");
///         wakes.wake();
///     }
/// });
/// drivers::run_indefinitely(&mut net, Mode::Concurrent, None, &signal, |net| {
///     for command in commands.try_iter() {
///         net.apply(command).expect("a place of u32");
///     }
///     if net.count(out.id()) == 3 {
///         signal.stop();
///     }
/// })?;
/// sender.join().expect("sent");
/// assert_eq!(net.count(out.id()), 3);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone, Default)]
pub struct RunSignal {
    inner: Arc<Signalling>,
}

/// What a [`RunSignal`] and its clones share.
#[derive(Default)]
struct Signalling {
    stopped: AtomicBool,
    /// The runs that listen now, each by a key and the sender of its
    /// channel.
    runs: Mutex<Listeners>,
}

#[derive(Default)]
struct Listeners {
    next: u64,
    each: Vec<(u64, Sender<Ping>)>,
}

impl RunSignal {
    /// A signal that has not been stopped.
    #[must_use]
    pub fn new() -> RunSignal {
        RunSignal::default()
    }

    /// Says that input has been sent to the run: a run that waits wakes,
    /// and the next round comes at once. A wake no run hears, before the
    /// run starts or after it ends, is lost, which loses no input, since
    /// `each_round` is called before the first round.
    pub fn wake(&self) {
        self.tell(Ping::Wake);
    }

    /// Ends the run: it stops at the start of its next round, and a run
    /// that waits, or waits out its pace, wakes now. What the program
    /// wrote before the stop is seen by the run.
    pub fn stop(&self) {
        self.inner.stopped.store(true, Ordering::Release);
        self.tell(Ping::Stop);
    }

    /// Whether [`stop`](RunSignal::stop) has been called on this signal or
    /// a clone of it.
    #[must_use]
    pub fn is_stopped(&self) -> bool {
        self.inner.stopped.load(Ordering::Acquire)
    }

    /// Sends `ping` to every run listening.
    fn tell(&self, ping: Ping) {
        let runs = self
            .inner
            .runs
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        for (_, run) in &runs.each {
            // A run that has ended hears nothing; it forgets the signal as
            // it goes.
            let _ = run.send(ping);
        }
    }

    /// Lets the run whose channel `to` is hear this signal, until the
    /// [`Listening`] is dropped.
    fn listen(&self, to: Sender<Ping>) -> Listening {
        let mut runs = self
            .inner
            .runs
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let key = runs.next;
        runs.next += 1;
        runs.each.push((key, to));
        Listening {
            signal: self.clone(),
            key,
        }
    }
}

impl std::fmt::Debug for RunSignal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RunSignal")
            .field("stopped", &self.is_stopped())
            .finish_non_exhaustive()
    }
}

/// A run listening to a [`RunSignal`]: dropped, the run hears it no more.
struct Listening {
    signal: RunSignal,
    key: u64,
}

impl Drop for Listening {
    fn drop(&mut self) {
        self.signal
            .inner
            .runs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .each
            .retain(|&(key, _)| key != self.key);
    }
}

/// A run's one channel, on which it hears transition functions come home,
/// its signal and each move of a source of real time moved by hand, and the
/// source its waits for a time count on.
struct Ears {
    to: Sender<Ping>,
    heard: Receiver<Ping>,
    /// The source of real time of the clock of the net run.
    source: RealTime,
    /// The run's ear on that source, if it is moved by hand.
    _time: Option<crate::clock::Listening>,
    /// Whether the run was woken since it last asked.
    rung: bool,
    /// The signal, for a run of [`run_indefinitely`].
    _signal: Option<Listening>,
}

impl Ears {
    /// A channel, which `signal` wakes, if there is one, and each move of
    /// `source`, if it is moved by hand.
    fn new(signal: Option<&RunSignal>, source: RealTime) -> Ears {
        let (to, heard) = mpsc::channel();
        let listening = signal.map(|signal| signal.listen(to.clone()));
        let moved = to.clone();
        let time = source.listen(Arc::new(move || {
            let _ = moved.send(Ping::Time);
        }));
        Ears {
            to,
            heard,
            source,
            _time: time,
            rung: false,
            _signal: listening,
        }
    }

    /// Takes every ping waiting, without waiting, noting a wake.
    fn try_hear(&mut self) {
        loop {
            match self.heard.try_recv() {
                Ok(ping) => self.note(ping),
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => unreachable!("{SENDER_ALIVE}"),
            }
        }
    }

    /// Waits for the next ping, or until `left` of the source's real time
    /// has passed, for good with none, noting a wake.
    fn hear_by(&mut self, left: Option<Duration>) {
        match self.source.hear(&self.heard, left) {
            Ok(Some(ping)) => self.note(ping),
            Ok(None) => {}
            Err(_) => unreachable!("{SENDER_ALIVE}"),
        }
    }

    fn note(&mut self, ping: Ping) {
        if ping == Ping::Wake {
            self.rung = true;
        }
    }

    /// Whether the run was woken since the last time this was asked: input
    /// was sent before it, for the program to take now.
    fn took_input(&mut self) -> bool {
        std::mem::take(&mut self.rung)
    }
}

/// What [`run_indefinitely`] goes by: the signal, the pace, none for a zero
/// one, and the program's code for each round.
struct Program<'b, F> {
    signal: &'b RunSignal,
    pace: Option<Duration>,
    each_round: F,
}

// ----- the loops -----------------------------------------------------------

/// [`Mode::Sequential`] for [`run`]: stop check, then a round
/// ([`sequential_round`]), each followed by the next at once once it has
/// launched or fired, or else, with nothing of the run's airborne, by the
/// end at rest ([`go_on_at_rest`]). On a clock that moves, the round that
/// begins at [`Limits::until`] is the last ([`end_at_until`]).
fn run_sequential(
    net: &mut Net,
    limits: Limits,
    tally: &mut Tally,
) -> Result<RunSummary, DriverError> {
    let crew = Crew::new(net, None, Box::new(hire), None);
    run_sequential_with(net, limits, tally, crew)
}

/// [`run_sequential`] with `crew`.
fn run_sequential_with(
    net: &mut Net,
    limits: Limits,
    tally: &mut Tally,
    crew: Crew,
) -> Result<RunSummary, DriverError> {
    let (ended, ending) = with_crew(net, tally, crew, |net, crew, tally, ending| {
        let _instant = limits.until.map(|until| crew.clock.run_until(until));
        loop {
            tally.begin_round(net);
            if crew.blocked.is_some() {
                return Ok(None);
            }
            let since = net.now();
            let last = until_reached(net, limits);
            let fired = sequential_round(net, crew, (limits, last), tally, ending)?.1;
            if last || crew.clock.run_is_over() {
                return Ok(match fired {
                    Fired::Stop => None,
                    _ => end_at_until(net, crew, limits, tally, ending),
                });
            }
            match fired {
                Fired::Stop => return Ok(None),
                Fired::WaitsFor(watches) => {
                    crew.wait_blocked(net, &watches, limits.until, since);
                }
                Fired::InFlight => crew.wait_for_its_own(net, since),
                Fired::Moved => {}
                // At its limit on launches it carries on what is under way, and
                // ends once none of that is in flight and no try is due that
                // can launch, by its last round where the clock has come to
                // its instant meanwhile.
                Fired::Nothing { since } if tally.capped(limits) => {
                    if crew.airborne() > 0 {
                        crew.wait_at_its_limit(net, limits.until, since);
                    } else if !until_reached(net, limits) {
                        return Ok(Some(Ended::Capped));
                    }
                }
                // Nothing could fire: what it took over may still free
                // something when it lands.
                Fired::Nothing { since } if crew.airborne() > 0 => {
                    crew.wait_in_flight(net, limits.until, since);
                }
                Fired::Nothing { since } if go_on_at_rest(net, limits, crew, tally, since) => {}
                Fired::Nothing { .. } => {
                    if let Some(ended) = crew.ends_at_rest(net, limits) {
                        return Ok(Some(ended));
                    }
                }
            }
        }
    });
    if let Some(fuse) = ending.fuse {
        return Err(fuse.error(net, tally.summary()));
    }
    if let Some(error) = ending.first_failure {
        return Err(stopped_by(net, error, tally.summary()));
    }
    match ended {
        Err(error) => Err(stopped_by(net, Stopped::Step(error), tally.summary())),
        Ok(ended) => Ok(ended.unwrap_or(Ended::Capped).summary(net, tally, limits)),
    }
}

/// How the rounds of a [`run`] ended where nothing stopped them.
// A run makes one, so that it is not boxed.
#[allow(clippy::large_enum_variant)]
enum Ended {
    /// At its limit on launches, nothing in flight and no try due that can
    /// launch: why is told once the run is over, asking no function.
    Capped,
    /// For what this says, read in the piece of work of its last round.
    Why(WhyEnded),
}

impl Ended {
    /// The run's summary.
    fn summary(self, net: &Net, tally: &Tally, limits: Limits) -> RunSummary {
        let why = match self {
            Ended::Capped => net.why_without_asking(EndReason::LaunchLimitReached, limits.until),
            Ended::Why(why) => why,
        };
        tally.summary_of(why)
    }
}

/// How a round of a sequential run went ([`sequential_round`]).
enum Fired {
    /// A failure, the fuse or a choice that could not be made, which
    /// `ending` keeps, stops the launching.
    Stop,
    /// Nothing may launch while functions the engine abandoned run, each
    /// of a transition switched off when its firing fails: the run waits
    /// for the return of one that these watch.
    WaitsFor(Vec<Arc<FunctionWatch>>),
    /// The round launched the tries due, or its fire fired.
    Moved,
    /// A firing of the net run, or one the run launched inside, is in flight:
    /// nothing new is chosen until it lands, so the run waits for a change.
    InFlight,
    /// The fire fired nothing, the clock reading `since` as it looked: what
    /// came due after that, the round did not see.
    Nothing { since: SystemTime },
}

/// A round of a sequential run, whether it runs to its end or until
/// stopped, up to and with its fire: the first landing
/// ([`Crew::land_tree`]); then,
/// unless a failure or a function the engine abandoned stops it,
/// the tries due in every net of the tree not held still launched, until none
/// is due, kept by the run, and then, with none of the net run in flight
/// ([`Crew::in_flight_in`]), one unnamed [`fire`](Net::fire), waited for,
/// what it launched and did not wait for kept by the run as well; a spent
/// fuse blows at that fire's choice of a firing that would launch. A run at
/// its limit on launches launches the tries due all the same, each its firing
/// carrying on (`firing.md` 27), and chooses nothing. `last`
/// says that it is the last round of a run given an instant. Returns
/// how many firings it landed or failed, and how it went.
///
/// # Errors
///
/// What a function the engine abandoned that the run does not wait for,
/// and the fire, end the run with.
fn sequential_round(
    net: &mut Net,
    crew: &mut Crew,
    (limits, last): (Limits, bool),
    tally: &mut Tally,
    ending: &mut Ending,
) -> Result<(u64, Fired), StepError> {
    // The firings of the net run in flight have held the run until now. Once
    // each has returned, its landing says whether that was past the run's
    // instant ([`landing`](crate::clock::SharedClock::landing)), however late
    // the clock reads as it lands; one that has not, still out or out of time,
    // has held the run past it where the clock reads later.
    let held = crew.watches_of_its_own(net.id());
    let landed = crew.land_tree(net, tally, ending);
    if crew.its_own_in_flight(net.id()) || held.iter().any(|watch| !watch.returned()) {
        crew.clock.held_the_run();
    }
    // A failure in the tree stops it, whoever launched or landed the
    // firing.
    if !ending.is_clear() {
        return Ok((landed, Fired::Stop));
    }
    crew.clock.last_launches(last);
    // A function found returned, here or in any net inside, is told and
    // left out.
    net.sweep_firings();
    net.tell_returned_within();
    // Nor may one that this found out of time wait for a return.
    if !ending.is_clear() {
        return Ok((landed, Fired::Stop));
    }
    // A function the engine abandoned whose transition is switched off when
    // its firing fails is waited for; another ends the run, naming each
    // such. At its limit on launches the run has nothing new to launch, and
    // so neither waits for one nor ends with it: it leaves the tries so held up.
    let capped = tally.capped(limits);
    match net.run_blocked() {
        Some(_) if capped => {}
        Some(Ok(watches)) => return Ok((landed, Fired::WaitsFor(watches))),
        Some(Err(refused)) => return Err(StepError::FunctionStillRunning(refused)),
        None => {}
    }
    // The tries due in every net of the tree that is not held still launch
    // before anything new is chosen, those that come due as one runs too,
    // kept by the run, judged by the count the tree keeps.
    let looked = net.now();
    let tries = Tries {
        crew: &mut *crew,
        limits,
        tally: &mut *tally,
        ending: &mut *ending,
        above: net.held_from_around(),
        until_none_due: true,
    };
    let tried = tries.launch(net) > 0;
    // A try the system gave no thread, or no executor took, ends the run.
    if !ending.is_clear() {
        return Ok((landed, Fired::Stop));
    }
    // A run whose instant has passed as the round went chooses nothing.
    let nothing = |since| match tried {
        true => Fired::Moved,
        false => Fired::Nothing { since },
    };
    if !crew.clock.run_launches() {
        return Ok((landed, nothing(net.now())));
    }
    // Each firing complete before the next begins: a firing of the net run
    // in flight, whoever launched it, and one that the run launched in a net
    // inside, land before anything new is chosen (`firing.md` 4).
    if crew.its_own_in_flight(net.id()) {
        let waits = if tried { Fired::Moved } else { Fired::InFlight };
        return Ok((landed, waits));
    }
    if capped {
        return Ok((landed, nothing(looked)));
    }
    let since = net.now();
    // A spent fuse blows at the fire's choice of a firing that would
    // launch, in whichever net of the tree, and nowhere else.
    let fuse = limits
        .error_after_n_firings
        .filter(|&limit| tally.launched >= limit);
    let fired = one_firing(net, tally, ending, (&crew.airborne, &mut crew.inside), fuse);
    // What the fire launched and did not wait for, the tries that came due
    // as it went, is the run's to land.
    crew.take_over(net);
    Ok(match fired? {
        // A failure its landings met launches nothing after it.
        _ if !ending.is_clear() => (landed, Fired::Stop),
        true => (landed, Fired::Moved),
        false => (landed, nothing(since)),
    })
}

/// Whether a run on a clock that moves has reached [`Limits::until`]: the
/// clock reads it or later.
fn until_reached(net: &Net, limits: Limits) -> bool {
    limits
        .until
        .is_some_and(|until| net.clock_rate() != Some(0.0) && net.now() >= until)
}

/// How a run on a clock that moves ends once the round that began at
/// [`Limits::until`] is done, or once a firing held it past that instant:
/// what is airborne lands, or
/// runs out of time, as at the end of any run, and nothing more launches.
/// Then it names what was due by the instant and did not launch, whether
/// or not a round more would launch it; with nothing left due it ends as a
/// limit ends it where its limit is spent or a round more would launch
/// something, and else says what it waits for ([`Net::left_at`]). It waits
/// for no function the engine abandoned. `None` where a failure, a wait
/// that would block or a choice that a round more could not make ends it. A
/// panic of the net's own code as a firing lands goes on once every firing
/// has landed, and so does one of a guard, a filter or a priority the
/// reading meets.
fn end_at_until(
    net: &mut Net,
    crew: &mut Crew,
    limits: Limits,
    tally: &mut Tally,
    ending: &mut Ending,
) -> Option<Ended> {
    crew.clock.end_run_instant();
    if let Some(panic) = crew.land_all(net, tally, ending) {
        resume_unwind(panic);
    }
    if crew.blocked.is_some() || ending.is_stopped() {
        return None;
    }
    let until = limits.until.expect("a run ends at an instant it was given");
    match net.why_at(until, tally.capped(limits)) {
        Ok(why) => Some(Ended::Why(why)),
        Err(failed) => {
            ending.fail(StepError::SelectionFailed(failed));
            None
        }
    }
}

/// What a run does with the net at rest, nothing of its own airborne:
/// true to go on. On a clock that stands still, given
/// [`Limits::until`], it advances the clock to the next thing due at or
/// before it and goes on, or to `until` itself and ends; an advance
/// refused, for something due that has not happened, ends it there, and so
/// does a firing still in flight in the tree (`firing.md` 4). In a net
/// inside another it moves the clock no further than the nets around allow
/// ([`Net::go_on_inside`]). On a
/// clock that moves, while a timed transition, or a try or the deadline of
/// a firing between tries in any net of the tree no firing holds still, a
/// passive place's included, is due later than `since`, the reading as the
/// round looked, or came due since, or short of `until`, it sleeps until
/// the next thing due or `until`,
/// whichever is first, on the clock's source of real time, and goes on: at
/// once for what came due since. Otherwise it ends. A run
/// about to end or sleep asks nothing again: its round's piece of work goes
/// on, and it goes on at once only where a change since the round lets
/// something launch ([`Crew::goes_on_at_once`]). On a clock that moves,
/// once the clock
/// reads `until` it goes on at once, to the round at `until`, the run's
/// last ([`end_at_until`]): what came due since the round looked is done
/// there.
fn go_on_at_rest(
    net: &mut Net,
    limits: Limits,
    crew: &mut Crew,
    tally: &Tally,
    since: SystemTime,
) -> bool {
    if net.clock_rate() == Some(0.0) {
        match limits.until {
            Some(until) if net.clock.is_inside() => {
                if net.go_on_inside(until) {
                    return true;
                }
            }
            // A firing the run could not land, in a net that an abandoned
            // function or a loan the program has not dropped keeps, holds the
            // clock where it is.
            Some(_) if net.summary().flights > 0 => {}
            Some(until) => match net.next_due() {
                Some(due) if due <= until => {
                    if net.advance().is_ok() {
                        return true;
                    }
                }
                _ => {
                    let _ = net.advance_to(until);
                }
            },
            None => {}
        }
        return crew.goes_on_at_once(tally, net.can_launch_now());
    }
    if limits.until.is_some_and(|until| net.now() >= until) {
        return true;
    }
    let waking = net.waking(since);
    if crew.goes_on_at_once(tally, waking.can_launch) {
        return true;
    }
    if !waking.due_later && limits.until.is_none() {
        return false;
    }
    let wake = match (waking.at, limits.until) {
        (Some(one), Some(other)) => Some(one.min(other)),
        (one, other) => one.or(other),
    };
    crew.wait_for_change_or(None, wake, &[]);
    true
}

/// A firing between tries, in the net `way` leads down to, whose next try a
/// run launches.
#[derive(Debug, Clone)]
struct Tried {
    firing: FiringId,
    transition: TransitionId,
    way: Way,
}

/// A try a run launched: the net it is in, and whether it is inline, its
/// function having run.
struct TryLaunch {
    net: NetId,
    inline: bool,
}

/// What a run launches the due tries of its tree with: its crew, which
/// keeps each, what a launch is judged against, and the nets held still
/// from above the net it is down at, by id.
struct Tries<'t> {
    crew: &'t mut Crew,
    limits: Limits,
    tally: &'t mut Tally,
    ending: &'t mut Ending,
    above: Vec<NetId>,
    /// Whether it looks until none is due, as a run that fires one firing at
    /// a time does, or once (`firing.md` 27).
    until_none_due: bool,
}

impl Tries<'_> {
    /// Launches the tries due in `net` and in every net inside it with a
    /// firing between tries, at any depth, but in a net held still and the
    /// nets inside it, in the order [`Net::each_try_due`] gives: the
    /// earliest due first, then the net a walk down the tree comes to
    /// first, then the lower firing id. Each is kept by the crew with the
    /// way down to its net, but an inline one, which lands here, and is
    /// tried again at once where it says so ([`Crew::try_again`]).
    /// Each net the look comes to first fails what is
    /// out of time there ([`Net::sweep_firings`]), a firing between tries past its
    /// deadline among them, whose try is then not launched; a failure is
    /// told to the run as any is. A thread the system refuses one with no
    /// call on a thread counted ends the run ([`ThreadUnavailable`]), and so
    /// does an async one's task that no executor takes ([`NoSpawner`]), the
    /// launching with it. Returns how many it launched.
    fn launch(self, net: &mut Net) -> usize {
        let Tries {
            crew,
            limits,
            tally,
            ending,
            mut above,
            until_none_due,
        } = self;
        let mut launched = 0;
        let mut sweep = |inner: &mut Net| {
            inner.sweep_firings();
        };
        net.each_try_due(
            until_none_due,
            &mut above,
            &mut sweep,
            &mut |net, each, _| {
                // The fuse or a failure ends the launching; the limit on
                // launches does not, a later try being no new launch.
                if ending.is_stopped() || !crew.clock.run_launches() {
                    return Went::Stop;
                }
                let tried = Tried {
                    firing: each.firing,
                    transition: each.transition,
                    way: each.way.clone(),
                };
                let Some(launch) = crew.launch_and_land_try(net, &tried, limits, tally, ending)
                else {
                    return Went::On;
                };
                launched += 1;
                if !launch.inline {
                    return Went::Launched;
                }
                launched += crew.try_again(net, &tried, limits, tally, ending);
                Went::Moved
            },
        );
        launched
    }
}

/// One round of a sequential run: an unnamed [`fire`](Net::fire), waited
/// for until its firing ends or goes between tries
/// ([`Net::fire_of_a_run`]). True when something fired; a failure, unless a cancel, is kept in
/// `ending` to stop the run, after any told before it. With `fuse`, the
/// limit on launches, spent: the fire's choice of a firing that would
/// launch, in whichever net, blows it, kept in `ending`, nothing fired.
///
/// Every landing in the tree within the fire is counted, whoever made it, as
/// [`each_round_counted`] counts one: the firing's own, and a try that a
/// net inside launched and landed as the fire went down into it; but for
/// that of a firing `airborne`, which the run counts as it accounts for it.
/// A fire that fails after its launch, as a function asked then does, has what
/// it reserved and launched counted too.
fn one_firing(
    net: &mut Net,
    tally: &mut Tally,
    ending: &mut Ending,
    (airborne, inside): (&ByFiring<Airborne>, &mut ByFiring<Firing>),
    fuse: Option<u64>,
) -> Result<bool, StepError> {
    let mut before = HashMap::new();
    counts_by_net(net, &mut before);
    let open: Vec<(NetId, &Firing)> = airborne
        .iter()
        .filter(|(_, each)| each.firing.outcome().is_none())
        .map(|(&(id, _), each)| (id, &each.firing))
        .collect();
    let mut blown = None;
    let fired = net
        .fire_of_a_run(
            &inside.values().cloned().collect::<Vec<_>>(),
            fuse.is_some().then_some(&mut blown),
        )
        .map_err(step_error);
    let mut after = HashMap::new();
    counts_by_net(net, &mut after);
    let (mut reserved, mut launched, mut landed) = (0, 0, 0);
    for (id, now) in &after {
        if let Some(then) = before.get(id) {
            reserved += now.reserved.saturating_sub(then.reserved);
            launched += now.launched.saturating_sub(then.launched);
            landed += now.landed.saturating_sub(then.landed);
        }
    }
    for (id, firing) in open {
        if before.contains_key(&id)
            && after.contains_key(&id)
            && firing.outcome().is_some_and(Outcome::landed)
        {
            landed = landed.saturating_sub(1);
        }
    }
    tally.landed += landed;
    if fired.is_err() {
        tally.reserved += reserved;
        tally.launched += launched;
    }
    let fired = fired?;
    if let (Some(limit), Some(blown)) = (fuse, blown) {
        ending.fuse = Some(Fuse {
            limit,
            transition: blown.transition,
            name: blown.name,
            path: blown.path,
        });
        return Ok(true);
    }
    let Some(firing) = fired else {
        return Ok(false);
    };
    tally.reserved += 1;
    // A firing reserved waits for its launch, which the run does not make.
    if firing.is_reserved() {
        return Ok(true);
    }
    tally.launched += 1;
    match firing.outcome() {
        // Counted as it was told.
        Some(Outcome::Failed(failed)) => {
            if failed.ends_a_run() {
                ending.fail(StepError::FiringFailed(failed.clone()));
            }
        }
        // Counted above, with every landing within the fire.
        Some(Outcome::Landed { .. }) => {}
        // Its try has failed: between tries, or on its next, due at once,
        // which the run lands as it goes on. One in a net inside is kept as
        // the run's own, for the run to wait for each later try of it.
        None if !firing.path().is_empty() => {
            inside.retain(|_, each| each.outcome().is_none());
            inside.insert((firing.net(), firing.id()), firing);
        }
        None => {}
    }
    Ok(true)
}

/// A refusal of a launching call as a run meets it.
fn step_error(error: NetError) -> StepError {
    match error {
        NetError::SelectionFailed(error) => StepError::SelectionFailed(error),
        NetError::FunctionStillRunning(error) => StepError::FunctionStillRunning(error),
        NetError::ThreadUnavailable(error) => StepError::ThreadUnavailable(error),
        NetError::NoSpawner(error) => StepError::NoSpawner(error),
        NetError::WaitWouldBlock(error) => StepError::WaitWouldBlock(error),
        NetError::NetHeld(error) => StepError::NetHeld(error),
        other => unreachable!("an unnamed fire is refused only for what stops the net: {other}"),
    }
}

/// [`Mode::Concurrent`] for [`run`]: rounds until one changes nothing with
/// nothing in flight.
///
/// The rounds are [`run_rounds`], with the [`Crew`]. However they end, the
/// firings still airborne, in the net and in the nets inside it, are landed
/// before the call returns: when the net is at rest or the limit is spent
/// there are none; when the fuse, a failure or a choice that cannot be made
/// said to stop launching, they are waited for and landed and then the call reports;
/// and when the net's own code panicked on this thread, they are waited for
/// and landed and then the panic goes on.
fn run_concurrent(
    net: &mut Net,
    limits: Limits,
    tally: &mut Tally,
    threads: Option<NonZeroUsize>,
) -> Result<RunSummary, DriverError> {
    let crew = Crew::new(net, threads, Box::new(hire), None);
    run_concurrent_with(net, limits, tally, crew)
}

/// [`run_concurrent`] with `crew`.
fn run_concurrent_with(
    net: &mut Net,
    limits: Limits,
    tally: &mut Tally,
    crew: Crew,
) -> Result<RunSummary, DriverError> {
    let (ended, ending) = with_crew(net, tally, crew, |net, crew, tally, ending| {
        let _instant = limits.until.map(|until| crew.clock.run_until(until));
        run_rounds(net, crew, limits, tally, ending)
    });

    if let Some(fuse) = ending.fuse {
        return Err(fuse.error(net, tally.summary()));
    }
    if let Some(error) = ending.first_failure {
        return Err(stopped_by(net, error, tally.summary()));
    }
    Ok(ended.unwrap_or(Ended::Capped).summary(net, tally, limits))
}

/// The summary of a [`run_indefinitely`] its signal stopped, which asks no
/// function to say why it ended ([`Net::why_without_asking`]). A firing found
/// dropped since the last round is ended first.
fn stopped(net: &mut Net, tally: &Tally) -> RunSummary {
    net.sweep_firings();
    tally.summary_of(net.why_without_asking(EndReason::Stopped, None))
}

/// The rounds of a concurrent [`run`]: each the first landing
/// ([`Crew::land_tree`]), the launch phase ([`launch_phase`]), then the
/// land phase ([`Crew::land_phase`]) and the tries it freed
/// ([`launch_tries_landed`]). A round that launched or
/// landed anything is followed by the next at once, but one whose only
/// change came before its choice, in its first landing, where a round
/// more would launch nothing ([`ends_with_its_round`]); one that did
/// neither ends the run with nothing in flight, and else waits
/// for a transition function to come home, the first firing airborne to
/// run out of time or the next instant due ([`Crew::wait_in_flight`]). On a
/// clock that moves, the round that begins at
/// [`Limits::until`] is the last, whatever is in flight, but where the
/// instant passed while an inline firing held the run. Once the limit on
/// launches is spent the rounds choose nothing: they land what is in flight and
/// launch the tries due, until nothing is in flight and none is due that can
/// launch (`firing.md` 27).
///
/// How it ended, where the net came to rest, a round having changed nothing
/// with nothing airborne, at its limit, or at its instant
/// ([`end_at_until`]). `None` when the fuse, a failure or a choice that
/// cannot be made said to stop launching, which `ending` records; what is
/// still airborne is the caller's to land.
fn run_rounds(
    net: &mut Net,
    crew: &mut Crew,
    limits: Limits,
    tally: &mut Tally,
    ending: &mut Ending,
) -> Option<Ended> {
    loop {
        tally.begin_round(net);
        if crew.blocked.is_some() {
            return None;
        }
        let since = net.now();
        // On a clock that moves, the round that begins at `until` is the
        // last.
        let last = until_reached(net, limits);
        let first = crew.land_tree(net, tally, ending);
        if ending.is_stopped() {
            return None;
        }
        crew.clock.last_launches(last);
        let launched = launch_phase(net, crew, limits, tally, ending);
        crew.clock.last_launches(false);
        if ending.is_stopped() {
            return None;
        }
        let after = crew.land_phase(net, tally, ending);
        if ending.is_stopped() {
            return None;
        }
        let tried = launch_tries_landed(net, crew, limits, tally, ending);
        if ending.is_stopped() {
            return None;
        }
        if last || crew.clock.run_is_over() {
            return end_at_until(net, crew, limits, tally, ending);
        }
        if launched > 0 || after > 0 || tried > 0 {
            continue;
        }
        let capped = tally.capped(limits);
        if first > 0 && (capped || !ends_with_its_round(net, crew)) {
            continue;
        }
        if capped {
            if crew.airborne() > 0 {
                crew.wait_at_its_limit(net, limits.until, since);
            } else if !until_reached(net, limits) {
                return Some(Ended::Capped);
            }
            continue;
        }
        // A function the engine abandoned whose transition is switched off
        // when its firing fails is waited for.
        if let Some(Ok(watches)) = net.run_blocked() {
            crew.wait_blocked(net, &watches, limits.until, since);
            continue;
        }
        if crew.airborne() == 0 {
            // Every net had its turn, and none had a firing.
            if go_on_at_rest(net, limits, crew, tally, since) {
                continue;
            }
            match crew.ends_at_rest(net, limits) {
                Some(ended) => return Some(ended),
                None => continue,
            }
        }
        crew.wait_in_flight(net, limits.until, since);
    }
}

/// Whether a concurrent round of a run that ends, which landed what had
/// come home as it began and then launched nothing, nothing changing after
/// its choice, is the run's last: nothing is in flight in the tree, nothing
/// there reads external state, which a round more would ask again, and a
/// round more would launch nothing ([`Net::would_launch`]), a hold its
/// choice ended counted. A round more would find what this one found; one
/// whose choice could not be made is made, and meets it.
fn ends_with_its_round(net: &Net, crew: &Crew) -> bool {
    crew.airborne() == 0 && !net.readiness().external && matches!(net.would_launch(), Ok(false))
}

/// The launch phase of a round: pass after pass over the net and every net
/// inside it ([`Pass::round`]), each judged on the marking the launches
/// before it left, until a pass launches nothing and lets go no net it
/// passed over as held still. From the first launch of a new firing to the
/// last nothing lands and nothing fails: an inline transition
/// function runs as it launches and lands in the land phase with the
/// others. A timed transition launches once in it, in whichever pass.
/// Returns how many firings it launched.
///
/// It is judged by the count the tree keeps ([`Net::threads_in_use`]): a
/// function come home since the round's first landing holds its share
/// until the land phase lands its firing. The
/// phase launches nothing once the fuse, a failure or a choice
/// that cannot be made has ended the launching, nor while a function the
/// engine abandoned has not returned ([`may_launch`]); and the tries due
/// alone once the limit on launches is spent.
fn launch_phase(
    net: &mut Net,
    crew: &mut Crew,
    limits: Limits,
    tally: &mut Tally,
    ending: &mut Ending,
) -> u64 {
    crew.collect();
    if ending.is_stopped() || !may_launch(net, crew, tally.capped(limits), ending) {
        return 0;
    }
    // The tries due in every net of the tree that is not held still launch
    // before anything new is chosen, whatever place holds the net and
    // whether a step enters it.
    let tries = Tries {
        crew: &mut *crew,
        limits,
        tally: &mut *tally,
        ending: &mut *ending,
        above: net.held_from_around(),
        until_none_due: false,
    };
    let mut launched = tries.launch(net) as u64;
    // What the tries left, a firing out of time among it, may keep the round
    // from launching; from here to its last launch nothing lands or fails.
    if tally.capped(limits) || ending.is_stopped() || !may_launch(net, crew, false, ending) {
        return launched;
    }
    let mut timed = Vec::new();
    let mut gone = HashMap::new();
    loop {
        let mut pass = Pass {
            crew: &mut *crew,
            limits,
            tally: &mut *tally,
            ending: &mut *ending,
            timed: &mut timed,
            gone: &mut gone,
            above: net.held_from_around(),
            passed_over: Vec::new(),
            let_go: Vec::new(),
        };
        let this = pass.round(net, &mut Way::new());
        // A net passed over while held, whose hold lapsed later in the
        // pass, has its turn in the next.
        let lapsed = pass
            .passed_over
            .iter()
            .any(|held| pass.let_go.contains(held));
        launched += this;
        if !ending.is_clear() {
            return launched;
        }
        if this == 0 && !lapsed {
            return launched;
        }
    }
}

/// Whether a round may launch, as far as the functions the engine abandoned
/// go. Not while one has not returned, in the net or in a net inside it,
/// which stops the run ([`DriverError::FunctionStillRunning`]);
/// but while a firing of the run's own is out of time, its function
/// abandoned or about to be, the round launches nothing and fails for
/// nothing here: its land phase fails that firing, as timed out, and that
/// is the error the run stops with. Nor does one fail a run whose limit on
/// launches is spent, `capped`, which would launch nothing new: it leaves the
/// tries so held up.
fn may_launch(net: &mut Net, crew: &Crew, capped: bool, ending: &mut Ending) -> bool {
    net.sweep_firings();
    net.tell_returned_within();
    match net.run_blocked() {
        None => true,
        // Each belongs to a transition switched off when its firing fails:
        // the run waits for their return.
        Some(Ok(_)) => false,
        Some(Err(refused)) => {
            if !capped && !crew.overdue() {
                ending.fail(StepError::FunctionStillRunning(refused));
            }
            false
        }
    }
}

/// What a concurrent round does once its land phase is over: the next tries
/// of the inline firings it landed that are due at once run
/// ([`Crew::try_landed_again`]), and then the tries due
/// in every net of the tree that is not held still launch, judged by the
/// count the landings left, so that a try waiting for a thread launches in
/// the round whose landing gave that thread back, the limit on launches spent
/// or not. None launches once the fuse or a failure has ended the launching,
/// nor while a
/// function the engine abandoned has not returned anywhere in the tree,
/// judged as at a launch phase ([`may_launch`]). Returns how many it
/// launched.
fn launch_tries_landed(
    net: &mut Net,
    crew: &mut Crew,
    limits: Limits,
    tally: &mut Tally,
    ending: &mut Ending,
) -> u64 {
    if ending.is_stopped() || !may_launch(net, crew, tally.capped(limits), ending) {
        return 0;
    }
    let again = crew.try_landed_again(net, limits, tally, ending);
    let tries = Tries {
        crew,
        limits,
        tally,
        ending,
        above: net.held_from_around(),
        until_none_due: false,
    };
    again + tries.launch(net) as u64
}

/// [`Mode::Sequential`] for [`run_indefinitely`]: a round is
/// [`run_sequential`]'s ([`sequential_round`]), then `each_round`. One that
/// landed, launched or fired nothing, and took no input, is followed by a
/// wait for a change where a firing of the net is in flight, else by a sleep
/// ([`Crew::sleep`]) rather than an end: the net is waiting. So while
/// a function the engine abandoned keeps the net from launching, the run
/// waits for the return of each such function where each one's transition
/// is switched off when its firing fails, and else ends naming each whose
/// transition is not.
fn endless_steps<F>(
    net: &mut Net,
    program: &mut Program<'_, F>,
    tally: &mut Tally,
) -> Result<RunSummary, DriverError>
where
    F: FnMut(&mut Net),
{
    let crew = Crew::new(net, None, Box::new(hire), Some(program.signal));
    let (ended, ending) = with_crew(net, tally, crew, |net, crew, tally, ending| {
        each_round_counted(net, tally, &mut program.each_round, &crew.airborne);
        crew.take_over(net);
        while !program.signal.is_stopped() && crew.blocked.is_none() {
            tally.begin_round(net);
            let started = crew.ears.source.elapsed();
            let looked = net.now();
            // An endless run has no limits.
            let (landed, fired) =
                sequential_round(net, crew, (Limits::default(), false), tally, ending)?;
            let in_flight = matches!(fired, Fired::InFlight);
            let since = match fired {
                Fired::Stop => return Ok(()),
                Fired::Moved | Fired::InFlight => None,
                Fired::WaitsFor(_) => Some(looked),
                Fired::Nothing { since } => Some(since),
            };
            // A failure the round met though its fire fired nothing stops
            // the run before `each_round`, as one met as it fired does.
            if !ending.is_clear() {
                return Ok(());
            }
            // A wake heard by now is for input sent before it, which
            // `each_round` now takes; one heard later is for the next round.
            crew.collect();
            let took = took_input(net, crew, tally, &mut program.each_round);
            if took {
                crew.take_over(net);
            }
            // A failure `each_round` met, in its own firing or the run's,
            // stops the run before it launches again.
            if !ending.is_clear() {
                return Ok(());
            }
            if in_flight && !took && landed == 0 {
                // The firing in flight lands before anything new is chosen.
                crew.wait_for_change(Some(program.signal));
            } else if let Some(since) = since
                && !took
                && landed == 0
            {
                crew.sleep(net, program.signal, since, tally);
            }
            pace(started, program, crew);
        }
        Ok(())
    });
    if let Some(error) = ending.first_failure {
        return Err(stopped_by(net, error, tally.summary()));
    }
    if let Err(error) = ended {
        return Err(stopped_by(net, Stopped::Step(error), tally.summary()));
    }
    Ok(stopped(net, tally))
}

/// Calls `each_round`, and says whether the round took input: the signal
/// woke the run since the last round, or `each_round` changed the net,
/// which moved its [`state_counter`](Net::state_counter). What
/// `each_round` did is counted ([`each_round_counted`]).
fn took_input<F>(net: &mut Net, crew: &mut Crew, tally: &mut Tally, each_round: &mut F) -> bool
where
    F: FnMut(&mut Net),
{
    let rung = crew.ears.took_input();
    let before = net.state_counter();
    each_round_counted(net, tally, each_round, &crew.airborne);
    rung || net.state_counter() != before
}

/// Calls `each_round` and counts in `tally` every firing it reserved,
/// launched and landed, in the net and in every net inside it that is
/// there both before and after the call: a run's summary counts everything
/// that happened while the run went on, whoever made it. A failure is
/// counted as it is told ([`Tally`]). The landing of a firing `airborne` is
/// not counted here, whoever made it: the run counts it as it accounts for
/// that firing ([`account`]).
fn each_round_counted<F>(
    net: &mut Net,
    tally: &mut Tally,
    each_round: &mut F,
    airborne: &HashMap<(NetId, FiringId), Airborne>,
) where
    F: FnMut(&mut Net),
{
    let mut before = HashMap::new();
    counts_by_net(net, &mut before);
    let open: Vec<(NetId, &Firing)> = airborne
        .iter()
        .filter(|(_, each)| each.firing.outcome().is_none())
        .map(|(&(id, _), each)| (id, &each.firing))
        .collect();
    tally.listener.program_acts(true);
    each_round(net);
    tally.listener.program_acts(false);
    let mut after = HashMap::new();
    counts_by_net(net, &mut after);
    let mut made = Counts::default();
    for (id, now) in &after {
        let Some(then) = before.get(id) else {
            continue;
        };
        made.reserved += now.reserved.saturating_sub(then.reserved);
        made.launched += now.launched.saturating_sub(then.launched);
        made.landed += now.landed.saturating_sub(then.landed);
    }
    for (id, firing) in open {
        if !(before.contains_key(&id) && after.contains_key(&id)) {
            continue;
        }
        if firing.outcome().is_some_and(Outcome::landed) {
            made.landed = made.landed.saturating_sub(1);
        }
    }
    tally.reserved += made.reserved;
    tally.launched += made.launched;
    tally.landed += made.landed;
}

/// The counts of each net, the net and every net inside it at any depth,
/// by id, into `out`.
fn counts_by_net(net: &Net, out: &mut HashMap<NetId, Counts>) {
    out.insert(net.id, net.counts());
    net.each_net_within(&mut |_, inner| counts_by_net(inner, out));
}

/// Waits out what is left of `program`'s pace since the round that began
/// when the crew's source of real time had passed `started`, hearing the
/// crew meanwhile; a stop ends the wait.
fn pace<F>(started: Duration, program: &Program<'_, F>, crew: &mut Crew) {
    let Some(pace) = program.pace else {
        return;
    };
    // A pace too long for the clock never ends but by the stop.
    let until = started.checked_add(pace);
    loop {
        let left = until.map(|until| until.saturating_sub(crew.ears.source.elapsed()));
        if program.signal.is_stopped() || left.is_some_and(|left| left.is_zero()) {
            return;
        }
        crew.hear_by(left);
    }
}

/// [`Mode::Concurrent`] for [`run_indefinitely`]: rounds until the signal
/// is stopped.
///
/// The rounds are [`endless_rounds`], with the [`Crew`], and the firings
/// still airborne are landed however they end, a panic of `each_round` or
/// of the net's own code included, as for [`run_concurrent`].
fn endless_concurrent<F>(
    net: &mut Net,
    program: &mut Program<'_, F>,
    tally: &mut Tally,
    threads: Option<NonZeroUsize>,
) -> Result<RunSummary, DriverError>
where
    F: FnMut(&mut Net),
{
    let crew = Crew::new(net, threads, Box::new(hire), Some(program.signal));
    let ((), ending) = with_crew(net, tally, crew, |net, crew, tally, ending| {
        endless_rounds(net, crew, program, tally, ending);
    });

    if let Some(error) = ending.first_failure {
        return Err(stopped_by(net, error, tally.summary()));
    }
    Ok(stopped(net, tally))
}

/// The rounds of a concurrent [`run_indefinitely`], until the signal is
/// stopped, or a failure or a choice that cannot be made ends them, which
/// `ending` records. Each is the first landing, the launch phase, the land
/// phase, the tries it freed ([`launch_tries_landed`]) and `each_round`;
/// one that launched or
/// landed anything, or took input, is followed by the next at once, after
/// the pace; one that did none of these
/// waits first, blocked, until a transition function comes home, the signal
/// wakes or stops the run, or the first firing airborne runs out of time. A
/// firing `each_round` launched is the run's to land from then on, in its
/// next round, and one of the run's that `each_round` ended is accounted
/// for as it returns, before the next launch phase
/// ([`Crew::account_ended`]). What is still airborne is the caller's to
/// land.
fn endless_rounds<F>(
    net: &mut Net,
    crew: &mut Crew,
    program: &mut Program<'_, F>,
    tally: &mut Tally,
    ending: &mut Ending,
) where
    F: FnMut(&mut Net),
{
    each_round_counted(net, tally, &mut program.each_round, &crew.airborne);
    crew.take_over(net);
    crew.account_ended(net, tally, ending);
    while ending.is_clear() && !program.signal.is_stopped() && crew.blocked.is_none() {
        tally.begin_round(net);
        let started = crew.ears.source.elapsed();
        let since = net.now();
        let first = crew.land_tree(net, tally, ending);
        if !ending.is_clear() {
            return;
        }
        let launched = launch_phase(net, crew, Limits::default(), tally, ending);
        if !ending.is_clear() {
            return;
        }
        let landed = first + crew.land_phase(net, tally, ending);
        if !ending.is_clear() {
            return;
        }
        let tried = launch_tries_landed(net, crew, Limits::default(), tally, ending);
        if !ending.is_clear() {
            return;
        }
        // A wake heard by now is for input sent before it, which
        // `each_round` now takes; one heard later is for the next round.
        crew.collect();
        let took = took_input(net, crew, tally, &mut program.each_round);
        if took {
            crew.take_over(net);
        }
        crew.account_ended(net, tally, ending);
        if !ending.is_clear() {
            return;
        }
        if !took && launched == 0 && landed == 0 && tried == 0 {
            crew.sleep(net, program.signal, since, tally);
        }
        pace(started, program, crew);
    }
}

// ----- one pass ------------------------------------------------------------

/// One pass of a round's launch phase over the net and every net inside it,
/// at any depth.
///
/// Each net takes its round as its places' [`Stepping`](crate::Stepping)
/// rules order it ([`Pass::round`]), and its own turn in it is one maximal
/// step of its own transitions ([`Pass::own`]): every launch its own
/// choice, every transition function handed to the one crew. Each firing
/// goes with the way down to the net that launched it, by which it lands.
/// The limits, a failure and a choice that cannot be made end the whole
/// pass, at whatever depth they are met, which `ending` records.
struct Pass<'p> {
    crew: &'p mut Crew,
    limits: Limits,
    tally: &'p mut Tally,
    ending: &'p mut Ending,
    /// The timed transitions launched or reserved in the launch phase so
    /// far, by net, in this pass and those before it.
    timed: &'p mut Vec<(NetId, TransitionId)>,
    /// The first group of each net, by id, that launched in the launch phase
    /// so far, in this pass and those before it: none after it launches.
    gone: &'p mut HashMap<NetId, Group>,
    /// The nets the nets around the one whose round it is hold still, at
    /// any depth inside it: a net may hold a net deeper than its own
    /// tokens' through a window.
    above: Vec<NetId>,
    /// The nets passed over in this pass for being held still.
    passed_over: Vec<NetId>,
    /// The nets a net let go of in this pass, at its own step.
    let_go: Vec<NetId>,
}

/// The groups a net gives the turn to launch to in a round, in their order
/// (`nets-inside-nets.md` 23).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Group {
    /// The nets in its inner-first places.
    InnerFirst,
    /// The net itself and the nets in its take-turns places.
    Ring,
}

impl Pass<'_> {
    /// One net's round in this pass, `way` the way down to it: the three
    /// groups of the [`Stepping`](crate::Stepping) rules, where each net a
    /// group lets go launches what its own rules let go, all of them
    /// together, and a group goes only where those before it have launched
    /// nothing in this round, in this pass or one before it. A firing in
    /// flight holds no group back, whoever launched it, nor does a
    /// reservation, which is no launch. Returns how many firings it launched
    /// or reserved, the nets inside it included.
    ///
    /// 1. Every net in an inner-first place.
    /// 2. The ring, from where its cursor says: this net's own step and
    ///    every net in a take-turns place, each in turn and every one in
    ///    every pass, so that none waits on another. The cursor moves to
    ///    each member that launched anything, this net included, a turn
    ///    that a panic ended too.
    /// 3. Every net in an outer-first place.
    ///
    /// The nets this net holds still ([`NetHeld`](crate::NetHeld)) take no
    /// round, in whichever group.
    fn round(&mut self, net: &mut Net, way: &mut Way) -> u64 {
        let mut began = 0;
        let round = net.round();
        let before = self.tally.launched;
        for member in &round.inner_first {
            if !self.ending.is_clear() {
                return began;
            }
            began += self.member(net, member, way);
        }
        self.note(net, Group::InnerFirst, before);
        if self.gone.get(&net.id) == Some(&Group::InnerFirst) {
            return began;
        }
        let before = self.tally.launched;
        for turn in &round.ring {
            if !self.ending.is_clear() {
                return began;
            }
            match turn {
                Turn::Own => {
                    let (own, ended) = self.turn(|pass| pass.own(net, way));
                    began += own;
                    if own > 0 {
                        net.took_own_turn();
                    }
                    resume(ended);
                }
                Turn::Member(member) => {
                    let (inside, ended) = self.turn(|pass| pass.member(net, member, way));
                    began += inside;
                    if inside > 0 {
                        net.ring_cursor = Some(RingCursor::of(member));
                    }
                    resume(ended);
                }
            }
        }
        self.note(net, Group::Ring, before);
        if self.gone.contains_key(&net.id) {
            return began;
        }
        // Asked afresh: this net's own step may have taken a token that
        // carries one, or put one in.
        for member in &net.outer_first() {
            if !self.ending.is_clear() {
                break;
            }
            began += self.member(net, member, way);
        }
        began
    }

    /// Takes `turn`, and hands back how many firings it launched or
    /// reserved, with the panic that ended it, if one did, to go on once the
    /// turn is counted.
    fn turn(&mut self, turn: impl FnOnce(&mut Self) -> u64) -> (u64, Option<Panic>) {
        let before = self.tally.reserved;
        match catch_unwind(AssertUnwindSafe(|| turn(self))) {
            Ok(began) => (began, None),
            Err(panic) => (self.tally.reserved - before, Some(panic)),
        }
    }

    /// Notes that `group` of `net` launched in this round where the run has
    /// launched more than `before`: the first group that did is kept.
    fn note(&mut self, net: &Net, group: Group, before: u64) {
        if self.tally.launched > before {
            let first = self.gone.entry(net.id).or_insert(group);
            *first = group.min(*first);
        }
    }

    /// A member's round, inside it, and how many firings it launched or
    /// reserved: none where it is a subnet held still by a firing of `net`
    /// in flight, it is held still for a firable transition that waits
    /// ([`NetHeld`]), or its token is no longer where it was.
    fn member(&mut self, net: &mut Net, member: &Member, way: &mut Way) -> u64 {
        if net.holds_member(member.id) || self.above.contains(&member.id) {
            // What is in flight in there lands; nothing new launches until
            // the transition that waits for it has been offered.
            self.passed_over.push(member.id);
            return 0;
        }
        if net.held(member) || net.idle_member(*member) {
            return 0;
        }
        let above = self.above.len();
        self.above.extend(net.holds.iter().map(|&(_, held)| held));
        let inside = net.within_member(member, |inner, level| {
            way.push(level);
            let inside = self.round(inner, way);
            way.pop();
            inside
        });
        self.above.truncate(above);
        inside.unwrap_or(0)
    }

    /// A net's own turn: one maximal step of its transitions
    /// ([`Net::step`]'s), each transition function handed to the crew with
    /// `way`, which returns how many it launched. The firing limit and the
    /// fuse end it short, and a choice that cannot be made or a thread the
    /// system refuses with nothing in flight ends it, each recorded in
    /// `ending`. The step works out what the net holds still, and a function
    /// that fails as it does ends it so too.
    fn own(&mut self, net: &mut Net, way: &Way) -> u64 {
        let before = net.holds.clone();
        let mut seats = CrewSeats {
            crew: &mut *self.crew,
            limits: self.limits,
            tally: &mut *self.tally,
            ending: &mut *self.ending,
            timed: &mut *self.timed,
            way,
            launched: 0,
        };
        let stepped = net.maximal_step(&mut seats);
        let launched = seats.launched;
        match stepped {
            Ok(_) => {}
            Err(StepError::SelectionFailed(error)) => {
                self.ending
                    .fail(StepError::SelectionFailed(error.along(way)));
            }
            Err(StepError::ThreadUnavailable(mut refused)) => {
                refused.path = way.iter().map(|level| level.step.clone()).collect();
                self.ending.fail(StepError::ThreadUnavailable(refused));
            }
            Err(StepError::NoSpawner(mut refused)) => {
                refused.path = way.iter().map(|level| level.step.clone()).collect();
                self.ending.fail(StepError::NoSpawner(refused));
            }
            Err(other) => {
                unreachable!(
                    "a maximal step fails only for a choice, a thread or a spawner: {other}"
                )
            }
        }
        for (_, held) in before {
            if !net.holds_member(held) {
                self.let_go.push(held);
            }
        }
        launched
    }
}

/// A run's seats for one net's maximal step: the crew's workers within the
/// run's thread limit, the firing limit and the fuse asked before each launch,
/// and each firing handed to the crew with the way down to its net.
struct CrewSeats<'c> {
    crew: &'c mut Crew,
    limits: Limits,
    tally: &'c mut Tally,
    ending: &'c mut Ending,
    /// The launch phase's timed transitions launched or reserved so far.
    timed: &'c mut Vec<(NetId, TransitionId)>,
    way: &'c Way,
    /// How many it launched.
    launched: u64,
}

impl CrewSeats<'_> {
    /// Notes `firing` of `net` if its transition is timed.
    fn note_timed(&mut self, net: &Net, firing: &Firing) {
        let transition = firing.transition();
        if net.kept.is_timed(transition.0 as usize) {
            self.timed.push((net.id(), transition));
        }
    }
}

impl Seats for CrewSeats<'_> {
    fn can_start(&self, net: &Net, transition: TransitionId) -> bool {
        self.crew.can_start(net, transition)
    }

    fn seat(&mut self, net: &Net, transition: TransitionId) -> Result<Option<Seat>, Unseated> {
        self.crew.seat(net, transition)
    }

    /// Asked before each launch: none once a failure has been told, which
    /// ends the step in one; nor once the run's instant has passed, but in
    /// the launch phase of its last round, or the firing limit is reached,
    /// which are no failure.
    fn more(&mut self) -> More {
        if self.ending.is_stopped() {
            return More::Fails;
        }
        if self.ending.capped || !self.crew.clock.run_launches() {
            return More::Ends;
        }
        self.ending.capped = self.tally.capped(self.limits);
        if self.ending.capped {
            More::Ends
        } else {
            More::Goes
        }
    }

    /// The fuse, asked of a choice before it launches, in whichever net:
    /// a reservation is no launch.
    fn may_launch(&mut self, net: &Net, chosen: TransitionId) -> bool {
        if let Some(limit) = self.limits.error_after_n_firings
            && self.tally.launched >= limit
            && !net.needs_no_seat(chosen)
        {
            self.ending.fuse = Some(Fuse {
                limit,
                transition: TransitionId::of(net.family(), chosen.0 as usize),
                name: net.transition_name(chosen),
                path: self.way.iter().map(|level| level.step.clone()).collect(),
            });
            return false;
        }
        true
    }

    fn timed_launched_earlier(&self, net: &Net, transition: TransitionId) -> bool {
        self.timed.contains(&(net.id(), transition))
    }

    fn launched(&mut self, net: &Net, firing: Firing) {
        self.tally.reserved += 1;
        self.tally.launched += 1;
        self.launched += 1;
        self.note_timed(net, &firing);
        self.crew.launched(net, self.way.clone(), firing);
    }

    /// Counted as a firing the run began, and so as a change in the round,
    /// but not airborne: the run does not launch it.
    fn reserved(&mut self, net: &Net, firing: Firing) {
        self.tally.reserved += 1;
        self.launched += 1;
        self.note_timed(net, &firing);
    }

    /// A change in the round, and airborne, but no firing the run began:
    /// counted once, at its first launch.
    fn tried(&mut self, net: &Net, firing: Firing) {
        self.launched += 1;
        self.crew.launched(net, self.way.clone(), firing);
    }

    fn wake(&self) -> Option<&crate::firing::Wake> {
        self.crew.wake.as_ref()
    }
}

/// A spent fuse that blew: the limit, and the transition about to launch,
/// with the way down to its net from the net run.
#[derive(Debug)]
struct Fuse {
    limit: u64,
    transition: TransitionId,
    name: String,
    path: Vec<PathStep>,
}

impl Fuse {
    /// The error a run returns for it, `net` the net run, which names the
    /// way down to the transition's net, and `summary` what the run did.
    fn error(self, net: &Net, summary: RunSummary) -> DriverError {
        DriverError::TooManyFirings {
            limit: self.limit,
            transition: self.transition,
            name: self.name,
            within: net.where_said(&self.path),
            path: self.path,
            summary: Box::new(summary),
        }
    }
}

/// What has told a loop to stop launching, as far as it has got: the firing
/// limit, the fuse, and the first failure or the first choice that could not
/// be made. A failure is heard from the run's listener, which every net of
/// the tree tells as the failure is told, whoever launched or landed the
/// firing, a cancel excepted, and as a key fails as a net a token carries
/// changes, whoever made the change.
#[derive(Debug, Default)]
struct Ending {
    capped: bool,
    fuse: Option<Fuse>,
    first_failure: Option<Stopped>,
    /// What the run listens for failures with, set on its net for the run's
    /// time ([`with_crew`]).
    listener: Arc<FailureListener>,
}

/// What a run stopped on, short of its limits: a step's error, a failed
/// firing among them, or a key that failed.
#[derive(Debug)]
enum Stopped {
    Step(StepError),
    Key(KeyRefused),
}

impl Ending {
    /// Takes in the first failure told since the run last asked, the run's
    /// error unless it has one already; a key that failed after one that
    /// did is kept beside it.
    fn hear(&mut self) {
        let Some(heard) = self.listener.take() else {
            return;
        };
        match (&mut self.first_failure, heard) {
            (None, Heard::Firing(failed)) => {
                self.first_failure = Some(Stopped::Step(StepError::FiringFailed(failed)));
            }
            (None, Heard::Key(refused)) => self.first_failure = Some(Stopped::Key(refused)),
            (Some(Stopped::Key(first)), Heard::Key(refused)) => first.beside(refused),
            (Some(Stopped::Step(_)), Heard::Key(refused)) => {
                crate::deep::logged_beside(&refused);
            }
            (Some(_), Heard::Firing(_)) => {}
        }
    }

    /// Nothing has: the loop goes on launching.
    fn is_clear(&mut self) -> bool {
        self.hear();
        !self.capped && self.fuse.is_none() && self.first_failure.is_none()
    }

    /// Whether anything but the firing limit has: the fuse, a failure or a
    /// choice that could not be made.
    fn is_stopped(&mut self) -> bool {
        self.hear();
        self.fuse.is_some() || self.first_failure.is_some()
    }

    /// The failed firing that is the run's own error, if one is.
    fn failed_firing(&self) -> Option<&FiringFailed> {
        match &self.first_failure {
            Some(Stopped::Step(StepError::FiringFailed(failed))) if self.fuse.is_none() => {
                Some(failed)
            }
            _ => None,
        }
    }

    /// Keeps `error` if it is the first, after a failure told before it.
    fn fail(&mut self, error: StepError) {
        self.hear();
        if self.first_failure.is_none() {
            self.first_failure = Some(Stopped::Step(error));
        }
    }
}

// ----- the crew ------------------------------------------------------------

/// A panic caught on the driver's thread, to go on once the firings
/// airborne have landed.
type Panic = Box<dyn Any + Send + 'static>;

/// The name each worker thread is given, which a panic message and a
/// debugger show.
const WORKER: &str = "petritype worker";

/// Why a signal can always be received while the run lives: its [`Ears`]
/// keep a sender of the channel for their whole life.
const SENDER_ALIVE: &str = "a run keeps a sender of its own channel for its whole life";

impl Airborne {
    /// Whether the try it watches is over and its firing goes on: between
    /// tries, or on a later try.
    fn tried(&self) -> bool {
        self.firing.is_between_tries() || self.firing.end.try_number() != self.watch.try_number
    }

    /// Whether the executor of its async function let go of its task, and
    /// the task has let go of the firing, so that its net can end it: the
    /// task is marked let go of before it drops what it held, the firing's
    /// mark among it, and the net ends the firing once the mark has lapsed.
    fn let_go(&self) -> bool {
        self.watch.let_go() && self.mark.strong_count() == 0
    }
}

/// A firing in flight the run lands: one it launched, or one it took over,
/// in flight when it started or launched by its `each_round`.
struct Airborne {
    /// The way down to the net it is in, empty for the net the run runs.
    way: Way,
    /// The firing, which says how it ended once it has.
    firing: Firing,
    /// Its transition function's watch, which says when its time is up.
    watch: Arc<FunctionWatch>,
    /// The mark of the try it watches, which lapses once nothing holds the
    /// firing ([`Flight::mark`](crate::transition::Flight::mark)).
    mark: Weak<FlightMark>,
    /// Where it stands in the order of the run's launches.
    launched: u64,
    /// Its transition's name: what its failure says should its net be gone
    /// when it runs out of time.
    name: String,
    /// Whether its transition function has come home, or it ended, its
    /// result waiting to be landed or accounted for.
    home: bool,
    /// Whether it is among [`Crew::home`], come home and held by nothing.
    queued: bool,
    /// Whether a firing has a token that carries its net, or an abandoned
    /// function keeps one, as the run last looked ([`Crew::look`]): it then
    /// neither lands nor fails until that is let go of, and tells the run
    /// nothing (`nets-inside-nets.md` 20).
    held: bool,
}

/// Something kept for each of several firings, by its net and its id there.
type ByFiring<T> = HashMap<(NetId, FiringId), T>;

/// The idle workers of a crew, each by the sender of a channel of its own
/// that it waits on for its next transition function.
type Idle = Mutex<Vec<Sender<Job>>>;

/// The worker threads of one run, the run's thread limit, and the channel
/// the run hears on.
///
/// A firing whose transition function needs a thread is launched only when
/// its function can start now: its share fits the run's [`ThreadLimit`],
/// and a worker is had for it, an idle one or one spawned for it. So no
/// function ever waits for a worker. The limit is the one
/// [`Mode::ConcurrentWith`] states, else the tree's thread limit in force,
/// judged against the tree's threads in use ([`Net::threads_in_use`]), every
/// call on a thread, whoever launched it: a function's
/// share is free once its firing lands, or its try's failure is recorded,
/// and an abandoned function's once its return is told, never as the
/// function comes home. A worker is reused for a later function
/// once its function has returned; a function of a transition with a
/// `per_thread` above 1 still has a worker of its own, and counts for its
/// share of the limit. An inline transition function runs on the driver's
/// thread as it launches, needs no worker and uses no share.
///
/// Each function's result waits with the net that launched it, and the
/// run's channel is told when it returns; the run lands it by the
/// way down to that net.
///
/// The workers are threads of their own, not of the call, because a
/// function the engine abandons at its real-time limit may run on after
/// the call: an idle one goes home once the crew is dropped, and one running
/// a function once that function returns. A worker the system refuses while
/// a function is in flight is a wait, as if the limit were reached, tried
/// again once a call's share is given back; with none in flight, the launch
/// is refused ([`ThreadUnavailable`]) before it takes anything.
struct Crew {
    /// The workers waiting for a transition function, the most recently
    /// freed last. A worker puts itself back as its function returns,
    /// before what came back is handed on, so a driver that hears of it
    /// finds it idle.
    idle: Arc<Idle>,
    /// The run's channel: it is told when a transition function comes home,
    /// and the signal wakes it.
    ears: Ears,
    /// The clock of the net run, which a recheck is due on.
    clock: Arc<SharedClock>,
    /// The firings come home, not yet landed.
    home: Vec<(NetId, FiringId)>,
    /// The inline firings a land phase landed whose tries failed, each next
    /// one due at once, in the order they landed: tried again before
    /// anything else launches ([`try_landed_again`](Crew::try_landed_again)).
    again: Vec<Tried>,
    /// How many firings the run has launched or taken over: the order of
    /// the next.
    launches: u64,
    /// The run's thread limit, judged against the tree's threads in use.
    thread_limit: ThreadLimit,
    /// Firings in flight the run lands, by the id of the net each is in
    /// and its id there.
    airborne: HashMap<(NetId, FiringId), Airborne>,
    /// What starts a worker's thread: [`hire`], but for a test.
    hire: Hire,
    /// What the net run calls when a transition function returns
    /// ([`Net::wake_on_return`]), for the functions it launches in the nets
    /// inside it.
    wake: Option<crate::firing::Wake>,
    /// What the run had launched, landed and failed when it last went on
    /// at once rather than end or sleep
    /// ([`goes_on_at_once`](Crew::goes_on_at_once)).
    went_on_at: Option<[u64; 3]>,
    /// The wait the run came to and did not make, for an async function
    /// whose executor runs on the calling thread: the run ends with it.
    blocked: Option<WaitWouldBlock>,
    /// While a firing airborne is held, the functions that may keep the token
    /// that carries its net once the firing that had it has ended
    /// ([`Net::may_keep_tokens`]): the return of one wakes the run.
    keepers: Vec<Arc<FunctionWatch>>,
    /// Each firing that a sequential run launched in a net inside and that did
    /// not end as its first try did: the run waits for each later try of it as
    /// for a firing of its own net.
    inside: ByFiring<Firing>,
    /// What a test does as the run is about to say why it ends, once.
    #[cfg(test)]
    about_to_end: Option<AboutToEnd>,
}

/// What a test does to the net run.
#[cfg(test)]
type AboutToEnd = Box<dyn FnOnce(&Net)>;

/// What starts a worker's thread, running what it is handed, or says why
/// the system would not.
type Hire = Box<dyn FnMut(Box<dyn FnOnce() + Send>) -> std::io::Result<()>>;

/// Starts a worker's thread, named [`WORKER`].
fn hire(work: Box<dyn FnOnce() + Send>) -> std::io::Result<()> {
    thread::Builder::new()
        .name(String::from(WORKER))
        .spawn(work)
        .map(drop)
}

impl Crew {
    /// A crew for a run of `net` of `threads` threads, else of the thread
    /// limit in force in the net's tree, that hears `signal` if it has one,
    /// and that takes over what is in flight in `net` and the nets inside
    /// it. A number stated is the limit in force in the tree from now on,
    /// until a call states another.
    fn new(
        net: &mut Net,
        threads: Option<NonZeroUsize>,
        hire: Hire,
        signal: Option<&RunSignal>,
    ) -> Crew {
        if let Some(threads) = threads {
            net.state_threads(threads);
        }
        let limit = net.threads();
        let clock = net.clock.shared();
        let mut crew = Crew {
            idle: Arc::default(),
            ears: Ears::new(signal, clock.real_time()),
            thread_limit: ThreadLimit::of(limit, Arc::clone(&clock)),
            clock,
            home: Vec::new(),
            again: Vec::new(),
            launches: 0,
            airborne: HashMap::new(),
            hire,
            wake: net.wake_in_force(),
            went_on_at: None,
            blocked: None,
            keepers: Vec::new(),
            inside: HashMap::new(),
            #[cfg(test)]
            about_to_end: None,
        };
        crew.take_over(net);
        crew
    }

    /// Takes over every firing in flight in `net` and the nets inside it
    /// that the run does not have yet, whose transition function the net
    /// started: in flight as the run starts, or launched by its
    /// `each_round`. The run lands them in its rounds, and their functions
    /// count against its thread limit. Each counts as landed or failed in its
    /// summary, not as launched by the run: one `each_round` launched was
    /// counted as it was made ([`each_round_counted`]). A later try of a
    /// firing the run has on a try since over is taken over in its place.
    fn take_over(&mut self, net: &Net) {
        self.let_go_of_tries_over();
        self.take_over_in(net, &mut Way::new());
        self.look(net);
    }

    /// Looks where the net of each firing airborne inside `net` is: the way
    /// to one whose token was moved is found anew, and one a firing has with
    /// its token, or an abandoned function keeps, is noted as held. A net in
    /// no place of the tree any more stays as it was, for its landing to
    /// find gone. A look at each level of each way, and through the tree
    /// only for a net that has moved.
    fn look(&mut self, net: &Net) {
        let mut held = false;
        for each in self.airborne.values_mut() {
            let mut along = net.lands_along(&each.way);
            if along == Along::Astray
                && let Some(target) = each.way.last().map(|level| level.id)
                && let Some(found) = net
                    .find_way(target)
                    .or_else(|| net.find_way_in_hold(target))
            {
                along = net.lands_along(&found);
                each.way = found;
            }
            each.held = along == Along::Held;
            each.queued &= !each.held;
            held |= each.held;
        }
        self.keepers.clear();
        if held {
            net.may_keep_tokens(&mut self.keepers);
            let airborne = &self.airborne;
            self.home
                .retain(|key| airborne.get(key).is_none_or(|each| !each.held));
        }
    }

    /// Puts each firing come home and held by nothing among those to land.
    fn queue_home(&mut self) {
        for (&key, each) in &mut self.airborne {
            if each.home && !each.held && !each.queued {
                each.queued = true;
                self.home.push(key);
            }
        }
    }

    fn take_over_in(&mut self, net: &Net, way: &mut Way) {
        for slot in &net.transitions {
            for flight in &slot.flights {
                // A firing reserved or between tries is not in flight.
                if flight.is_waiting() || self.airborne.contains_key(&(net.id, flight.id)) {
                    continue;
                }
                // One whose transition function the caller runs and lands
                // itself, as this crate's tests do, is left to it.
                if !flight.end.is_minded() {
                    continue;
                }
                let Some(firing) = net.firing_in_flight(flight.id) else {
                    continue;
                };
                self.launched(net, way.clone(), firing);
            }
        }
        net.each_net_within(&mut |step, inner| {
            way.push(Level { step, id: inner.id });
            self.take_over_in(inner, way);
            way.pop();
        });
    }

    /// Whether a transition function of `transition` of `net` can start now
    /// as far as the thread limit goes: an inline one always, one on a
    /// thread when its share fits.
    fn can_start(&self, net: &Net, transition: TransitionId) -> bool {
        let slot = &net.transitions[transition.0 as usize];
        !slot.needs_thread() || self.thread_limit.fits(slot.share())
    }

    /// Where the transition function of a firing of `transition` of `net`
    /// will run, a transition [`can_start`](Crew::can_start) says can: on
    /// the driver's thread for an inline transition, else on an idle
    /// worker, or on one started for it. `Ok(None)` when the system refuses
    /// a thread while a transition function is in flight: the run waits for
    /// a thread from now on, until a call's share is given back.
    ///
    /// An async function's task goes to the tree's spawner, and takes no
    /// worker.
    ///
    /// # Errors
    ///
    /// [`ThreadUnavailable`] when the system refuses a thread and no
    /// transition function is in flight on one, so that no landing could
    /// free one; [`NoSpawner`] when no executor takes an async function's
    /// task.
    fn seat(&mut self, net: &Net, transition: TransitionId) -> Result<Option<Seat>, Unseated> {
        let slot = &net.transitions[transition.0 as usize];
        if slot.inline {
            return Ok(Some(Seat::Inline));
        }
        if slot.function.is_async() {
            return net
                .task_seat(transition)
                .map(Some)
                .map_err(Unseated::Spawner);
        }
        let idle = self
            .idle
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pop();
        if let Some(worker) = idle {
            return Ok(Some(Seat::Thread(worker)));
        }
        let (jobs, first) = mpsc::channel::<Job>();
        let pool = Arc::downgrade(&self.idle);
        match (self.hire)(Box::new(move || work(first, &pool))) {
            Ok(()) => Ok(Some(Seat::Thread(jobs))),
            Err(_) if self.thread_limit.is_busy() => {
                self.thread_limit.refuse();
                self.clock.set_thread_refused(true);
                Ok(None)
            }
            Err(error) => Err(Unseated::Thread(ThreadUnavailable {
                transition,
                name: slot.name.clone(),
                reason: error.to_string(),
                path: Vec::new(),
                names: None,
                stays: None,
            })),
        }
    }

    /// Keeps a firing in flight in `net`, with the way down to that net,
    /// its transition function started: launched by the run, or taken over.
    /// Its share of the thread limit is counted in until the run takes it
    /// back to land or end it, and the run is told when its function comes
    /// home.
    fn launched(&mut self, net: &Net, way: Way, firing: Firing) {
        let slot = &net.transitions[firing.transition.0 as usize];
        let flight = slot
            .flight(firing.id)
            .expect("a firing kept by the run is in flight in its net");
        self.launches += 1;
        firing.end.arm(&self.ears.to);
        self.airborne.insert(
            (net.id, firing.id),
            Airborne {
                way,
                watch: Arc::clone(&flight.watch),
                mark: Weak::clone(&flight.mark),
                launched: self.launches,
                name: slot.name.clone(),
                home: false,
                queued: false,
                held: false,
                firing,
            },
        );
    }

    /// Firings in flight the run waits for: each it lands, one held by the
    /// token that carries its net among them while the return of a function
    /// may let go of that ([`look`](Crew::look)). The firing that has such a
    /// token is airborne itself.
    fn airborne(&self) -> usize {
        self.airborne
            .values()
            .filter(|each| !each.held || !self.keepers.is_empty())
            .count()
    }

    /// Whether a firing airborne may land or fail, held by nothing: what a
    /// run that ends waits for.
    fn may_land(&self) -> bool {
        self.airborne.values().any(|each| !each.held)
    }

    /// Whether a sequential round waits for the firing `key`, airborne,
    /// before it chooses anything new: a firing of the net `id`, the net run,
    /// whoever launched it, or one that the run launched in a net inside.
    fn is_its_own(&self, id: NetId, key: &(NetId, FiringId)) -> bool {
        key.0 == id || self.inside.contains_key(key)
    }

    /// Whether a firing that [`is_its_own`](Crew::is_its_own) is in flight.
    fn its_own_in_flight(&self, id: NetId) -> bool {
        self.airborne.keys().any(|key| self.is_its_own(id, key))
    }

    /// The watch of the try of each firing in flight that
    /// [`is_its_own`](Crew::is_its_own).
    fn watches_of_its_own(&self, id: NetId) -> Vec<Arc<FunctionWatch>> {
        let own = self
            .airborne
            .iter()
            .filter(|(key, _)| self.is_its_own(id, key));
        own.map(|(_, each)| Arc::clone(&each.watch)).collect()
    }

    /// Waits, blocked, until one of the functions the engine abandoned
    /// that `watches` watch returns, or the run is woken: what a run with
    /// nothing airborne does while such functions keep its net from
    /// launching and their transitions are switched off when their firings
    /// fail ([`Net::run_blocked`]). Not once `signal` is stopped: a look
    /// at the run's channel since may have taken what the stop told it. Nor
    /// past `wake`, once the net's clock reads it: the run's instant, since
    /// it waits for no return past that (`time.md` 21), or something due
    /// that a round does though nothing may launch. A clock that stands
    /// still never comes to it meanwhile.
    ///
    /// One whose executor runs on the calling thread is not waited for: the
    /// run is blocked, and ends.
    fn wait_for_returns(
        &mut self,
        net: &Net,
        watches: &[Arc<FunctionWatch>],
        signal: Option<&RunSignal>,
        wake: Option<SystemTime>,
    ) {
        if signal.is_some_and(RunSignal::is_stopped) {
            return;
        }
        let blocking = net.abandoned_everywhere().into_iter().find(|each| {
            each.watch.would_block() && watches.iter().any(|watch| Arc::ptr_eq(watch, &each.watch))
        });
        if let Some(each) = blocking {
            self.blocked.get_or_insert(WaitWouldBlock {
                firing: Some(each.firing),
                transition: each.transition,
                name: each.name,
                path: Vec::new(),
                names: None,
            });
            return;
        }
        let mut returned = false;
        for watch in watches {
            returned |= watch.arm_return(&self.ears.to);
        }
        if !returned {
            let left = wake.and_then(|wake| self.clock.real_time_until(wake));
            self.ears.hear_by(left);
        }
    }

    /// What a run that ends does while the functions the engine abandoned
    /// that `watches` watch keep its net from launching: with nothing
    /// airborne it waits for the return of one
    /// ([`wait_for_returns`](Crew::wait_for_returns)), and else for that or
    /// a change ([`wait_for_change_or`](Crew::wait_for_change_or)); either
    /// way, on a clock that moves, until the net's clock reads `until` at the
    /// latest, where its last round begins ([`end_at_until`]), or the
    /// deadline of a firing between tries, which a round fails whoever holds
    /// the run up, its round having looked at `since`
    /// ([`Net::deadline_between_tries_since`]).
    fn wait_blocked(
        &mut self,
        net: &Net,
        watches: &[Arc<FunctionWatch>],
        until: Option<SystemTime>,
        since: SystemTime,
    ) {
        let deadline = net.deadline_between_tries_since(since);
        let wake = until.into_iter().chain(deadline).min();
        if self.airborne() == 0 {
            self.wait_for_returns(net, watches, None, wake);
        } else {
            self.wait_for_change_or(None, wake, watches);
        }
    }

    /// What a run that ends does with firings airborne once its round, which
    /// looked at `since`, has nothing to do: it waits for a change
    /// ([`wait_for_change_or`](Crew::wait_for_change_or)), and on a clock
    /// that moves no longer than until the next thing due that a round does
    /// with a firing in flight, a timed transition, a try, the deadline of a
    /// firing between tries or a recheck ([`Net::waking`]), or until the
    /// clock reads `until`, where its last round begins, whichever is first
    /// (`time.md` 21).
    fn wait_in_flight(&mut self, net: &Net, until: Option<SystemTime>, since: SystemTime) {
        let wake = net.waking(since).at.into_iter().chain(until).min();
        self.wait_for_change_or(None, wake, &[]);
    }

    /// What a run at its limit on launches does with firings airborne once its
    /// round, which looked at `since`, has nothing to do: it waits as
    /// [`wait_in_flight`](Crew::wait_in_flight) says, but for a try or the
    /// deadline of a firing between tries alone, since it launches nothing
    /// else, which asks no function of a designer's.
    fn wait_at_its_limit(&mut self, net: &Net, until: Option<SystemTime>, since: SystemTime) {
        let next_try = net.next_try_wake_since(since);
        let wake = next_try.into_iter().chain(until).min();
        self.wait_for_change_or(None, wake, &[]);
    }

    /// What a sequential run does while a firing that
    /// [`is_its_own`](Crew::is_its_own) is in flight, its round having looked at `since`: nothing new is chosen
    /// until that lands, so that beside a change only a try, or the deadline
    /// of a firing between tries, wakes it ([`Net::next_try_wake_since`]),
    /// which asks no function of a designer's.
    fn wait_for_its_own(&mut self, net: &Net, since: SystemTime) {
        self.wait_for_change_or(None, net.next_try_wake_since(since), &[]);
    }

    /// The first firing airborne, its function still out, that a wait of
    /// the run would block: its function is async, and its executor runs
    /// tasks only on the calling thread. Not one whose task the executor
    /// let go of, which nothing need run: the run waits for the task to let
    /// go of the firing, which tells it.
    fn would_block(&self) -> Option<WaitWouldBlock> {
        let mut blocking: Vec<&Airborne> = self
            .airborne
            .values()
            .filter(|each| {
                !each.home
                    && !each.held
                    && !each.firing.end.has_returned()
                    && !each.watch.let_go()
                    && each.watch.would_block()
            })
            .collect();
        blocking.sort_unstable_by_key(|each| each.launched);
        blocking.first().map(|each| WaitWouldBlock {
            firing: Some(each.firing.id),
            transition: each.firing.transition(),
            name: each.name.clone(),
            path: each.way.iter().map(|level| level.step.clone()).collect(),
            names: None,
        })
    }

    /// Whether a firing airborne whose transition function has not come
    /// home is out of time: out of its real-time limit, or past its
    /// deadline. Not one held, which fails only once its net is let go.
    fn overdue(&self) -> bool {
        self.airborne
            .values()
            .any(|each| !each.home && !each.held && each.watch.ran_out().is_some())
    }

    /// Takes every ping waiting, without waiting, and notes each transition
    /// function come home, or firing ended, since: its result kept to be
    /// landed, of one held once its net is let go. Its share of the thread
    /// limit stays counted until then. Come home by one moment, handed back,
    /// as a landing that begins with this judges every function's return.
    fn collect(&mut self) -> LandingBegan {
        self.ears.try_hear();
        let began = self.clock.landing_begins();
        for each in self.airborne.values_mut() {
            // A try a call of the net landed meanwhile, its firing between
            // tries or on its next, is done with here too.
            // A task its executor let go of comes home with nothing, once
            // it has let go of the firing: its landing ends the firing, and
            // what tells the run comes after that.
            each.home |= each.firing.end.returned_by(&began, &each.watch)
                || each.firing.outcome().is_some()
                || each.tried()
                || each.let_go();
        }
        self.queue_home();
        began
    }

    /// Waits for one ping, or for `left` of real time, for good with none,
    /// unless a transition function has come home or a firing ended
    /// meanwhile, and collects.
    fn hear_by(&mut self, left: Option<Duration>) {
        if !self.arm() {
            self.ears.hear_by(left);
        }
        self.collect();
    }

    /// Asks every transition function still out to tell the run when it
    /// returns, in place of whoever it told, as a `wait` of the program's
    /// `each_round` asks the functions of its net: true when one has come
    /// home already, or its firing ended, or its task, let go of, has let
    /// go of it, so that there is nothing to wait for. Asked after arming:
    /// what tells of a task let go of went to whoever was told before. One
    /// held is not asked, whose return lets nothing land.
    fn arm(&self) -> bool {
        let mut ready = false;
        let out = |each: &&Airborne| !each.home && !each.held;
        for each in self.airborne.values().filter(out) {
            ready |= each.firing.end.arm(&self.ears.to)
                || each.let_go()
                || each.firing.outcome().is_some()
                || each.tried();
        }
        ready
    }

    /// Why the run, whose round found nothing to do, ends: `None` where it goes
    /// on, a thread that it waited for having been given back since
    /// ([`Net::why_at_rest`]).
    fn ends_at_rest(&mut self, net: &Net, limits: Limits) -> Option<Ended> {
        #[cfg(test)]
        if let Some(act) = self.about_to_end.take() {
            act(net);
        }
        let why = net.why_at_rest(limits.until);
        if why.is_none() {
            // Read again: a call of another net of the tree may have stated
            // another thread limit.
            self.thread_limit = ThreadLimit::of(net.threads(), Arc::clone(&self.clock));
            std::thread::yield_now();
        }
        why.map(Ended::Why)
    }

    /// Whether a run about to end or sleep goes on at once instead: a
    /// change since its round looked, a firing landed or a function that
    /// returned, lets something launch now. It asks nothing again: what
    /// reads external state answers as it did in the round, whose piece of
    /// work this is. Once only until a round launches, lands or fails
    /// something, which `tally` counts: should none, the run ends or sleeps
    /// as before, so it never spins.
    fn goes_on_at_once(&mut self, tally: &Tally, can_launch: bool) -> bool {
        let done = tally.done();
        if !can_launch || self.went_on_at == Some(done) {
            return false;
        }
        self.went_on_at = Some(done);
        true
    }

    /// What an endless run whose round changed nothing does, the clock
    /// having read `since` as it looked: it works out its wake in its
    /// round's piece of work, asking nothing again, and sleeps until then
    /// ([`wait_for_change_or`](Crew::wait_for_change_or)), or goes on at
    /// once where a change since lets something launch
    /// ([`goes_on_at_once`](Crew::goes_on_at_once)).
    fn sleep(&mut self, net: &Net, signal: &RunSignal, since: SystemTime, tally: &Tally) {
        // Nothing launches until the functions the engine abandoned return,
        // each of a transition switched off when its firing fails.
        if let Some(Ok(watches)) = net.run_blocked() {
            // A deadline or a recheck may come meanwhile.
            let waking = net.waking(since);
            if self.airborne() == 0 {
                self.wait_for_returns(net, &watches, Some(signal), waking.at);
            } else {
                self.wait_for_change_or(Some(signal), waking.at, &watches);
            }
            return;
        }
        let waking = net.waking(since);
        if !self.goes_on_at_once(tally, waking.can_launch) {
            self.wait_for_change_or(Some(signal), waking.at, &[]);
        }
    }

    /// Waits, blocked, until a transition function comes home, the signal
    /// wakes or stops the run, or the first firing airborne whose function
    /// is still out runs out of time: what a round that changed nothing is
    /// followed by. No fixed time and no polling: with nothing airborne and
    /// no signal, it waits for good.
    fn wait_for_change(&mut self, signal: Option<&RunSignal>) {
        self.wait_for_change_or(signal, None, &[]);
    }

    /// [`wait_for_change`](Crew::wait_for_change), or until the net's
    /// clock reaches `recheck`, the time an answer the net keeps holds
    /// until, if that comes first: never on a clock that stands still,
    /// which no real time moves. Or until one of the functions the engine
    /// abandoned that `watches` watch returns, whose return may let
    /// something launch, a firing airborne or not; or one that may keep the
    /// token of a net in which a firing airborne is held, whose return lets
    /// that land.
    fn wait_for_change_or(
        &mut self,
        signal: Option<&RunSignal>,
        recheck: Option<SystemTime>,
        watches: &[Arc<FunctionWatch>],
    ) {
        loop {
            self.collect();
            if !self.home.is_empty() || self.ears.rung || signal.is_some_and(RunSignal::is_stopped)
            {
                return;
            }
            let mut returned = false;
            for watch in watches.iter().chain(&self.keepers) {
                returned |= watch.arm_return(&self.ears.to);
            }
            if returned {
                return;
            }
            let recheck = recheck.and_then(|at| self.clock.real_time_until(at));
            let earliest = match (self.earliest_out(), recheck) {
                (Some(out), Some(recheck)) => Some(out.min(recheck)),
                (out, recheck) => out.or(recheck),
            };
            if earliest.is_some_and(|earliest| earliest.is_zero()) {
                return;
            }
            if let Some(refused) = self.would_block() {
                self.blocked.get_or_insert(refused);
                return;
            }
            self.hear_by(earliest);
        }
    }

    /// The real time left before the first firing airborne runs out of
    /// its real-time limit or reaches its deadline, of those whose
    /// transition function is still out, but one held, whose limit passes
    /// unnoticed until its net is let go.
    fn earliest_out(&self) -> Option<Duration> {
        self.airborne
            .values()
            .filter(|each| !each.home && !each.held)
            .map(|each| each.watch.ends_in())
            .min()
    }

    /// Lands every firing come home, net by net, a net before the nets
    /// inside it, each net's by firing id, as [`Net::land_down`] lands them,
    /// each in the net it is in, and accounts for how it ended: of the
    /// landing that `began`. Returns how many there were.
    fn land_home(
        &mut self,
        net: &mut Net,
        began: &LandingBegan,
        tally: &mut Tally,
        ending: &mut Ending,
    ) -> u64 {
        in_walk_order(net, &mut self.home, |&key| key);
        self.home.reverse();
        let mut landed = 0;
        while let Some(key) = self.home.pop() {
            // Taken back before it lands, so that a panic as it lands leaves
            // nothing airborne for good.
            if let Some(each) = self.airborne.remove(&key) {
                let let_go = each.watch.let_go();
                land(net, &each.way, each.firing.id, let_go, Some(began));
                account(&each, None, tally, ending);
            }
            landed += 1;
        }
        landed
    }

    /// Notes the inline firings airborne whose tries have just failed, each
    /// next one due at once, net by net as they landed, for
    /// [`try_landed_again`](Crew::try_landed_again).
    fn note_due_at_once(&mut self, net: &mut Net) {
        let failed = self
            .airborne
            .values()
            .filter(|each| each.firing.is_between_tries());
        let mut again: Vec<(NetId, Tried)> = failed
            .map(|each| {
                let tried = Tried {
                    firing: each.firing.id,
                    transition: each.firing.transition,
                    way: each.way.clone(),
                };
                (each.firing.net, tried)
            })
            .collect();
        again.retain(|(_, tried)| tries_again_at_once(net, tried));
        in_walk_order(net, &mut again, |(net, tried)| (*net, tried.firing));
        self.again.extend(again.into_iter().map(|(_, tried)| tried));
    }

    /// [`launch_try`](Crew::launch_try), and, of an inline try,
    /// [`land_tried`](Crew::land_tried): one call on the net run, so that the
    /// keys the two change are asked for once, as it has landed, and no key
    /// is asked with the try in flight between them. A key that failed is
    /// told to the run then, before anything else launches (`firing.md` 4).
    fn launch_and_land_try(
        &mut self,
        net: &mut Net,
        tried: &Tried,
        limits: Limits,
        tally: &mut Tally,
        ending: &mut Ending,
    ) -> Option<TryLaunch> {
        net.one_call(
            |_| false,
            |net| {
                let launch = self.launch_try(net, tried, limits, tally, ending)?;
                if launch.inline {
                    self.land_tried(net, launch.net, tried.firing, tally, ending);
                }
                Some(launch)
            },
        )
    }

    /// Launches the next try of `tried`, due, whose firing the crew keeps
    /// from then on, an inline one's function having run. `None` where it
    /// did not launch, a thread it could not have, or no executor for its
    /// task, ending the run.
    fn launch_try(
        &mut self,
        net: &mut Net,
        tried: &Tried,
        limits: Limits,
        tally: &mut Tally,
        ending: &mut Ending,
    ) -> Option<TryLaunch> {
        let mut timed = Vec::new();
        // A net no longer where the walk found it launches nothing.
        let (launched, launch) = net
            .within_way(&tried.way, |inner, _| {
                let mut seats = CrewSeats {
                    crew: &mut *self,
                    limits,
                    tally,
                    ending: &mut *ending,
                    timed: &mut timed,
                    way: &tried.way,
                    launched: 0,
                };
                let launched = inner.launch_due_try(tried.firing, tried.transition, &mut seats);
                let launch = TryLaunch {
                    net: inner.id,
                    inline: inner.transitions[tried.transition.0 as usize].inline,
                };
                (launched, launch)
            })
            .ok()?;
        match launched {
            Ok(launched) => launched.then_some(launch),
            Err(refused) => {
                let path = tried.way.iter().map(|level| level.step.clone()).collect();
                ending.fail(refused.at(path));
                None
            }
        }
    }

    /// Lands the inline try of firing `firing` of the net `id` that the run
    /// just launched, before anything else launches.
    fn land_tried(
        &mut self,
        net: &mut Net,
        id: NetId,
        firing: FiringId,
        tally: &mut Tally,
        ending: &mut Ending,
    ) {
        self.home.retain(|&home| home != (id, firing));
        if let Some(each) = self.airborne.remove(&(id, firing)) {
            land(net, &each.way, firing, false, None);
            account(&each, None, tally, ending);
        }
    }

    /// Runs and lands the next tries of `tried`, whose try has just failed
    /// here, where each is due at the instant the last failed, before any
    /// other launches (`firing.md` 27), until the firing ends, a wait
    /// follows a try, or a failure stops the run. How many it launched.
    fn try_again(
        &mut self,
        net: &mut Net,
        tried: &Tried,
        limits: Limits,
        tally: &mut Tally,
        ending: &mut Ending,
    ) -> usize {
        let mut launched = 0;
        while !ending.is_stopped() && tries_again_at_once(net, tried) {
            let launch = self.launch_and_land_try(net, tried, limits, tally, ending);
            if launch.is_none() {
                break;
            }
            launched += 1;
        }
        launched
    }

    /// Runs the next tries, due at once, of each inline firing a land phase
    /// landed, in the order they landed
    /// ([`try_again`](Crew::try_again)): what a round does once it has
    /// landed every one it launched. How many it launched.
    fn try_landed_again(
        &mut self,
        net: &mut Net,
        limits: Limits,
        tally: &mut Tally,
        ending: &mut Ending,
    ) -> u64 {
        let mut launched = 0;
        for tried in std::mem::take(&mut self.again) {
            launched += self.try_again(net, &tried, limits, tally, ending);
        }
        launched as u64
    }

    /// Forgets every try airborne that is over, its firing between tries or on
    /// a later try, which is taken over anew while in flight
    /// ([`take_over`](Crew::take_over)). Returns how many.
    fn let_go_of_tries_over(&mut self) -> u64 {
        let over: Vec<(NetId, FiringId)> = self
            .airborne
            .iter()
            .filter(|(_, each)| each.firing.outcome().is_none() && each.tried())
            .map(|(&key, _)| key)
            .collect();
        for &key in &over {
            self.home.retain(|&home| home != key);
            self.airborne.remove(&key);
        }
        over.len() as u64
    }

    /// Accounts for every firing airborne that has ended already, in the
    /// order the firings were launched: what a call of the program's
    /// `each_round` ended, by a wait, a catch-up or a cancel, or a round's
    /// first landing ([`land_tree`](Crew::land_tree)). Nothing of such a
    /// firing is left to land, so it is accounted for before the run
    /// launches again. Returns how many it accounted for, a try over among
    /// them.
    fn account_ended(&mut self, net: &mut Net, tally: &mut Tally, ending: &mut Ending) -> u64 {
        let mut accounted = self.let_go_of_tries_over();
        let mut ended: Vec<(u64, (NetId, FiringId))> = self
            .airborne
            .iter()
            .filter(|(_, each)| each.firing.outcome().is_some())
            .map(|(&key, each)| (each.launched, key))
            .collect();
        ended.sort_unstable_by_key(|&(launched, _)| launched);
        for (_, key) in ended {
            self.home.retain(|&home| home != key);
            if let Some(each) = self.airborne.remove(&key) {
                let let_go = each.watch.let_go();
                land(net, &each.way, each.firing.id, let_go, None);
                account(&each, None, tally, ending);
                accounted += 1;
            }
        }
        accounted
    }

    /// What a round does before anything else, and again once it has
    /// launched (`firing.md` 2, 4): what has come home lands and what is out
    /// of time fails in the net run and in every net inside it, a net before
    /// the nets inside it, each net's by firing id ([`Net::land_down`]), each
    /// firing of the run's it ended accounted for. So the round judges its
    /// launches with no share held by a call that had come back as it began.
    /// Then, in the same order, what had come home or was out of time as
    /// this began in a net the walk did not come to. What comes home
    /// meanwhile waits for the next landing, so that a net lands before the
    /// nets inside it whenever their functions return. Waits for nothing. Returns how many landed, failed or ended their try.
    fn land_tree(&mut self, net: &mut Net, tally: &mut Tally, ending: &mut Ending) -> u64 {
        self.land_walk(net, false, tally, ending)
    }

    /// The land phase of a round: [`land_tree`](Crew::land_tree), each inline
    /// firing whose try failed and whose next is due at once noted for
    /// [`try_landed_again`](Crew::try_landed_again).
    fn land_phase(&mut self, net: &mut Net, tally: &mut Tally, ending: &mut Ending) -> u64 {
        self.land_walk(net, true, tally, ending)
    }

    fn land_walk(
        &mut self,
        net: &mut Net,
        again: bool,
        tally: &mut Tally,
        ending: &mut Ending,
    ) -> u64 {
        self.look(net);
        let began = self.collect();
        let out_of_time = self.out_of_time();
        net.land_down_as(&began);
        self.look(net);
        self.queue_home();
        if again {
            self.note_due_at_once(net);
        }
        self.account_ended(net, tally, ending)
            + self.land_home(net, &began, tally, ending)
            + self.time_up(net, out_of_time, tally, ending)
    }

    /// The firings airborne that are out of time, out of their real-time
    /// limit or past their deadline, whose transition functions have not come
    /// home, held by nothing.
    fn out_of_time(&self) -> Vec<(NetId, FiringId)> {
        self.airborne
            .iter()
            .filter(|(_, each)| !each.home && !each.held && each.watch.ran_out().is_some())
            .map(|(&key, _)| key)
            .collect()
    }

    /// Fails each firing of `due`, out of its real-time limit or past its
    /// deadline ([`out_of_time`](Crew::out_of_time)), that is airborne still,
    /// net by net as they land ([`land_home`](Crew::land_home)), in the net it
    /// is in: its tokens back, a [`Failed`](crate::Event::Failed) of kind
    /// [`TimedOut`](crate::FailureKind::TimedOut) or
    /// [`DeadlinePassed`](crate::FailureKind::DeadlinePassed), by the limit
    /// it ran out of first, and the run stopped. A transition function
    /// that has not returned is abandoned. Returns how many it failed.
    fn time_up(
        &mut self,
        net: &mut Net,
        mut due: Vec<(NetId, FiringId)>,
        tally: &mut Tally,
        ending: &mut Ending,
    ) -> u64 {
        due.retain(|key| self.airborne.contains_key(key));
        in_walk_order(net, &mut due, |&key| key);
        let mut failed = 0;
        for key in due {
            let each = &self.airborne[&key];
            let ended = ended_in(net, &each.way, key.1);
            // Its try ran out of time, and the firing is between tries.
            if each.firing.outcome().is_none() && each.tried() {
                self.airborne.remove(&key);
                failed += 1;
                continue;
            }
            // Its transition function returned in time: its result is on
            // its way home.
            if matches!(ended, Some(None)) && each.firing.outcome().is_none() {
                continue;
            }
            let each = self
                .airborne
                .remove(&key)
                .expect("a firing due is airborne");
            // A net no longer in the tree took its firing with it.
            let gone = || {
                FiringFailed::ran_out(
                    &each.watch,
                    each.firing.transition,
                    each.name.clone(),
                    !each.home,
                )
            };
            let gone = ended.is_none().then(gone);
            account(&each, gone, tally, ending);
            failed += 1;
        }
        failed
    }

    /// Waits for every firing still airborne to come home or run out of
    /// time, and lands each, those come home together net by net
    /// ([`land_home`](Crew::land_home)): the drain a run ends with, however its
    /// loop ended. A wait that would block an async function's executor on
    /// the calling thread is not made: what is still airborne then is left
    /// in flight. So is a firing in a net an abandoned function keeps with its
    /// token, for whose return a run that ends does not wait, for the first
    /// call that lands once it has returned (`firing.md` 4). A panic of the net's own code while one lands (a key
    /// function of an output place) is kept, and the landing goes on with
    /// the rest; the first one kept is returned, to go on after them.
    fn land_all(&mut self, net: &mut Net, tally: &mut Tally, ending: &mut Ending) -> Option<Panic> {
        let mut panicked = None;
        loop {
            self.look(net);
            if !self.may_land() {
                break;
            }
            let landing = catch_unwind(AssertUnwindSafe(|| {
                let began = self.collect();
                if self.land_home(net, &began, tally, ending) > 0 {
                    return;
                }
                let earliest = self.earliest_out();
                if earliest.is_some_and(|earliest| earliest.is_zero()) {
                    let due = self.out_of_time();
                    self.time_up(net, due, tally, ending);
                } else if let Some(refused) = self.would_block() {
                    // Left in flight, for `catch_up`.
                    self.blocked.get_or_insert(refused);
                } else {
                    self.hear_by(earliest);
                }
            }));
            if let Err(panic) = landing {
                panicked.get_or_insert(panic);
            }
            if self.blocked.is_some() {
                break;
            }
        }
        panicked
    }
}

/// How a firing the run took back ended, accounted for: a landing counted,
/// and a failure that ends the run kept in `ending`, after any told before
/// it. A cancel ends no run. A failure told was counted as it was told
/// ([`Tally`]); `gone` is its failure when its net left the tree with it,
/// told nowhere, and counted here. One with no outcome and nowhere to have
/// ended went with its token.
fn account(each: &Airborne, gone: Option<FiringFailed>, tally: &mut Tally, ending: &mut Ending) {
    let failed = match each.firing.outcome() {
        Some(Outcome::Landed { .. }) => {
            tally.landed += 1;
            return;
        }
        Some(Outcome::Failed(failed)) => failed.clone(),
        None => match gone {
            Some(gone) => {
                tally.failed += 1;
                gone
            }
            None => return,
        },
    };
    if failed.ends_a_run() {
        ending.fail(StepError::FiringFailed(failed.along(&each.way)));
    }
}

/// What became of firing `firing` of the net `way` leads down to, once its
/// time is up, in that net: `Some(Some(failure))` when it ended there now,
/// `Some(None)` while its transition function, returned in time, has a
/// result on its way, and `None` when it is not in flight there, ended
/// already by a call of that net's that noticed it, or when the net is in
/// no place of the tree any more, gone with its token, and the firing with
/// it.
fn ended_in(net: &mut Net, way: &[Level], firing: FiringId) -> Option<Option<FiringFailed>> {
    let target = way.last().map(|level| level.id);
    let end = |inner: &mut Net, _: &[Level]| inner.end_if_timed_out(firing);
    match net.within_way(way, end) {
        Ok(found) => found,
        Err(end) => target
            .and_then(|target| net.find_way(target))
            .and_then(|found| net.within_way(&found, end).ok())
            .flatten(),
    }
}

/// A worker's life: wait on `first` for a transition function, run it, put
/// itself back among the crew's idle workers, then hand on what came back,
/// and wait again, on a channel of its own, until the crew is gone.
///
/// A worker is idle again before it hands on what came back, so a driver
/// that hears of a landing finds the worker free for the next function, and
/// a run of functions one at a time keeps one worker. A function's panic is
/// caught, so no worker dies of one. Nor does it die of a panic as it hands
/// on what came back, a late result's token whose `Drop` panics as it is
/// let go of here: the crew may have handed the idle worker its next
/// function already, so the panic is let go, its message still reaching
/// stderr through the panic hook, and kept for the return of a function the
/// engine abandoned ([`FunctionWatch::keep_late_panic`]).
fn work(first: Receiver<Job>, idle: &Weak<Idle>) {
    let mut jobs = first;
    while let Ok(Job { work, then }) = jobs.recv() {
        // Done with the firing as this goes, however it goes, as a
        // transition function's own thread is: what lets the net find an
        // abandoned function returned and the tokens it held free.
        let done = Done(Arc::clone(&work.watch));
        let returned = work.run();
        let next = idle.upgrade().map(|idle| {
            let (worker, next) = mpsc::channel();
            idle.lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(worker);
            next
        });
        if let Err(payload) = catch_unwind(AssertUnwindSafe(|| then(returned))) {
            // Let go of here whether or not it is kept.
            let _ = done.0.keep_late_panic(payload);
        }
        drop(done);
        // The crew is gone: no more functions.
        let Some(next) = next else {
            return;
        };
        jobs = next;
    }
}

/// The frame of a run, written once for every loop: a [`Crew`], the loop
/// `rounds` run with it, and then every firing still airborne, in the net
/// and in the nets inside it, landed or ended at its limit however the loop
/// ended. A panic of the loop, or of the net's own code while a firing
/// lands, goes on once they have all come home. What the loop returned
/// comes back with what told it to stop launching. The run listens for the
/// failures told in the net's tree from before the loop to its last
/// landing, and each but the one it ends with is then kept for
/// [`Net::failed_beside_call_error`].
fn with_crew<T>(
    net: &mut Net,
    tally: &mut Tally,
    mut crew: Crew,
    rounds: impl FnOnce(&mut Net, &mut Crew, &mut Tally, &mut Ending) -> T,
) -> (T, Ending) {
    let mut ending = Ending::default();
    tally.listener = Arc::clone(&ending.listener);
    net.listen_for_failures(Arc::clone(&ending.listener));
    let ended = catch_unwind(AssertUnwindSafe(|| {
        rounds(net, &mut crew, tally, &mut ending)
    }));
    if let Some(refused) = crew.blocked.take() {
        ending.fail(StepError::WaitWouldBlock(refused));
    }
    let failed = ended.is_err() || ending.is_stopped();
    ending.listener.run_ends();
    // Nothing goes home in flight, whichever way the loop ended, but what a
    // wait would block on.
    let landed = crew.land_all(net, tally, &mut ending);
    if let Some(refused) = crew.blocked.take() {
        ending.fail(StepError::WaitWouldBlock(refused));
    }
    ending.hear();
    net.stop_listening(&ending.listener);
    let panicked = ended.is_err() || landed.is_some();
    let own = if panicked {
        None
    } else {
        ending.failed_firing()
    };
    net.keep_failed_beside_a_run(ending.listener.take_failures(), own, failed);
    match (ended, landed) {
        (Ok(turned), None) => (turned, ending),
        // The crew goes with the unwind, and so the idle workers go home.
        (Err(panic), _) | (Ok(_), Some(panic)) => resume_unwind(panic),
    }
}

// ----- the pieces the loops share ------------------------------------------

/// Sorts `each`, whose nets and firings `of` tells, net by net: `net` and
/// every net inside it in walk order, a net before the nets inside it, then
/// those in no place of the tree any more; each net's by firing id.
fn in_walk_order<T>(net: &Net, each: &mut [T], of: impl Fn(&T) -> (NetId, FiringId)) {
    fn walk(net: &Net, order: &mut HashMap<NetId, usize>) {
        order.insert(net.id, order.len());
        net.each_net_within(&mut |_, inner| walk(inner, order));
    }
    if each.len() < 2 {
        return;
    }
    let mut order = HashMap::new();
    walk(net, &mut order);
    each.sort_by_key(|each| {
        let (net, firing) = of(each);
        (order.get(&net).copied().unwrap_or(usize::MAX), firing.get())
    });
}

/// Whether the next try of `tried`, whose last has just failed, runs straight
/// away ([`Net::tries_again_at_once`]).
fn tries_again_at_once(net: &mut Net, tried: &Tried) -> bool {
    net.within_way(&tried.way, |inner, _| {
        inner.tries_again_at_once(tried.firing, tried.transition)
    })
    .unwrap_or(false)
}

/// Lands firing `firing` of the net `way` leads down to from the one the
/// driver runs, if its result waits there: the net the driver runs, or a
/// net inside it, each level found by its place, its token's id and its
/// net's id. What each net on the way logged is lifted into the net around it
/// on the way back up, as an unnamed `fire` lifts it, and each token on the way
/// indexed again.
///
/// The way was found as the run last looked ([`Crew::look`]), with no token
/// on it taken or read. A firing landed since may have moved one, whose net
/// is then looked for by its id wherever it is in the tree, and the firing
/// lands there. A net that is in no place of the tree
/// any more has gone with its token, and so does the firing.
///
/// Of the landing that `began`, if within one.
fn land(
    net: &mut Net,
    way: &[Level],
    firing: FiringId,
    let_go: bool,
    began: Option<&LandingBegan>,
) {
    // One whose task its executor let go of has no result waiting: a
    // sweep of its net ends it.
    let land_or_sweep = |inner: &mut Net| {
        if inner.land_firing(firing, began).is_none() && let_go {
            inner.sweep_firings_but(None, began);
        }
    };
    let Some(target) = way.last().map(|level| level.id) else {
        land_or_sweep(net);
        return;
    };
    let here = |inner: &mut Net, _: &[Level]| land_or_sweep(inner);
    let Err(here) = net.within_way(way, here) else {
        return;
    };
    if let Some(found) = net.find_way(target) {
        // The net, found where it is now; it lands by that way, which
        // leads to it, so this is never refused.
        let _ = net.within_way(&found, here);
    }
}

/// The error a run returns for what stopped it: a failed firing, a choice
/// that could not be made, a key that failed, or what stops the net, its
/// way named from `net`, the net run.
fn stopped_by(net: &Net, error: Stopped, summary: RunSummary) -> DriverError {
    let summary = Box::new(summary);
    let error = match error {
        Stopped::Step(error) => error,
        Stopped::Key(error) => {
            return DriverError::KeyRefused {
                summary,
                error: Box::new(error),
            };
        }
    };
    match error.named_from(net) {
        StepError::FiringFailed(error) => DriverError::FiringFailed {
            summary,
            error: Box::new(error),
        },
        StepError::SelectionFailed(error) => DriverError::SelectionFailed { summary, error },
        StepError::FunctionStillRunning(error) => {
            DriverError::FunctionStillRunning { summary, error }
        }
        StepError::ThreadUnavailable(error) => DriverError::ThreadUnavailable { summary, error },
        StepError::NoSpawner(error) => DriverError::NoSpawner { summary, error },
        StepError::WaitWouldBlock(error) => DriverError::WaitWouldBlock { summary, error },
        StepError::NetHeld(error) => DriverError::NetHeld { summary, error },
    }
}

/// The per-call bookkeeping every loop keeps: how many launches this call
/// has attempted, how many of them landed and how many failed, in the net
/// and in the nets inside it, whose firings the net's own
/// [`counts`](Net::counts) leave out. Every failure told in the tree while
/// the run goes is counted by the run's listener, whoever ended the firing,
/// a cancel included; `failed` counts only those told nowhere.
#[derive(Debug, Default)]
struct Tally {
    reserved: u64,
    launched: u64,
    landed: u64,
    failed: u64,
    /// The run's listener, set by [`with_crew`], which counts the failures
    /// told in the tree.
    listener: Arc<FailureListener>,
    /// The piece of work of the round under way, held until the next round
    /// begins or the run ends: a round that launches nothing, the check
    /// before the run ends and what it says it waits for are one, and ask
    /// each designer's function once of the same tokens.
    work: Option<crate::clock::Work>,
}

impl Tally {
    /// Ends the piece of work of the last round, and begins the next
    /// round's.
    fn begin_round(&mut self, net: &Net) {
        self.work = None;
        self.work = Some(net.begin_need());
    }
}

impl Tally {
    /// What the run has launched, landed and failed so far: what a round
    /// that does any of these changes.
    fn done(&self) -> [u64; 3] {
        [self.launched, self.landed, self.failed()]
    }

    /// How many firings failed while the run went, in the tree.
    fn failed(&self) -> u64 {
        self.failed + self.listener.failed()
    }

    /// Whether [`stop_after_n_firings`](Limits::stop_after_n_firings) has
    /// been reached, which is checked before a launch and never after one.
    /// It counts launches: a reservation does not count, its launch would.
    fn capped(&self, limits: Limits) -> bool {
        limits
            .stop_after_n_firings
            .is_some_and(|limit| self.launched >= limit)
    }

    /// What the call did, of one that failed.
    fn summary(&self) -> RunSummary {
        RunSummary {
            counts: Counts {
                reserved: self.reserved,
                launched: self.launched,
                landed: self.landed,
                failed: self.failed(),
            },
            ..RunSummary::default()
        }
    }

    /// The same, with why the call ended.
    fn summary_of(&self, why: WhyEnded) -> RunSummary {
        RunSummary {
            quiesced: why.reasons.contains(&EndReason::AtRest),
            waiting: why.waiting,
            ended_because: why.reasons.first().copied(),
            reasons: why.reasons,
            waits_for: why.waits_for,
            ..self.summary()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Clock, Launch, Lent, NetBuilder, TakeArc};

    fn no_worker(_: Box<dyn FnOnce() + Send>) -> std::io::Result<()> {
        Err(std::io::Error::other("no threads here"))
    }

    /// With no worker to be had, a concurrent run launches nothing that is
    /// not inline: the launch is refused before it takes anything, and the
    /// run stops with the refusal, having run the inline functions it
    /// could.
    #[test]
    fn without_a_worker_a_run_launches_only_inline_functions_and_stops() {
        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("Inbox");
        let near = b.place::<u32>("Near");
        let far = b.place::<u32>("Far");
        b.seed(inbox, [1]);
        b.seed(near, [2]);
        b.transition(
            "Here",
            (TakeArc::new(near).named("near"),),
            (far.named("far").passing_on("near"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .inline();
        let away = b
            .transition(
                "Away",
                (TakeArc::new(inbox).named("inbox"),),
                (far.named("far").passing_on("inbox"),),
                |n: Lent<u32>| (n.pass_on(),),
            )
            .id();
        let mut net = b.build().unwrap();
        let mut tally = Tally::default();

        let crew = Crew::new(&mut net, None, Box::new(no_worker), None);
        let error = run_concurrent_with(&mut net, Limits::default(), &mut tally, crew)
            .expect_err("no worker for Away");
        let DriverError::ThreadUnavailable { summary, error } = error else {
            panic!("{error}");
        };
        assert_eq!(
            (error.transition, error.reason.as_str()),
            (away, "no threads here")
        );
        assert_eq!(summary.counts.launched, 1, "Here, inline, and not Away");
        assert_eq!(net.count(inbox.id()), 1, "Away took nothing");
        assert_eq!(net.count(far.id()), 1, "Here landed");
        assert!(net.in_flight().is_empty());
    }

    /// A run that no worker can be had for, with none in flight, fails, though
    /// it launched something: what it holds still stays as at its first offer
    /// (`nets-inside-nets.md` 21). `Crush` takes the idle car, or `Weigh`
    /// launches while `Crush` waits for the busy one, and then `Paint` is
    /// refused. What is busy is an async function, on no thread, polled as
    /// `Paint` is refused.
    #[test]
    fn without_a_worker_a_run_keeps_the_holds_of_its_first_offer() {
        for takes_the_idle_car in [true, false] {
            let car = |radios: u32| {
                let mut b = NetBuilder::new();
                b.exposed();
                let radio = b.place::<u32>("Radio");
                b.seed(radio, 0..radios);
                let arc = (TakeArc::new(radio).named("radio"),);
                b.transition_async("Remove radio", arc, (), |_: crate::Loan<u32>| async {});
                b.build().unwrap()
            };
            let mut b = NetBuilder::new();
            let yard = b.place_nested::<Net>("Yard");
            let [loads, paints] = ["Loads", "Paints"].map(|name| b.place::<u32>(name));
            let busy = car(1);
            let busy_id = busy.id();
            if takes_the_idle_car {
                b.seed(yard, [car(0)]);
            } else {
                b.seed(loads, [1]);
            }
            b.seed(yard, [busy]);
            b.seed(paints, [1]);
            let arc = (TakeArc::new(yard).named("car"),);
            let crush = b
                .transition("Crush", arc, (), |_: Lent<Net>| {})
                .auto_concurrency(2)
                .inline()
                .id();
            let arc = (TakeArc::new(loads).named("load"),);
            b.transition("Weigh", arc, (), |_: Lent<u32>| {}).inline();
            let arc = (TakeArc::new(paints).named("paint"),);
            b.transition("Paint", arc, (), |_: Lent<u32>| {});
            let mut net = b.build().unwrap();
            let kept = Arc::new(Mutex::new(Vec::new()));
            let keeps = Arc::clone(&kept);
            net.set_spawner(crate::Spawner::on_own_threads(move |task| {
                keeps.lock().unwrap().push(task);
                Ok(())
            }))
            .unwrap();
            let token = net.tokens(yard.id()).last().unwrap().0;
            net.nested_scope(yard.id(), token, |nets| {
                let remove = nets[0].1.transition_named("Remove radio").unwrap();
                nets[0].1.fire(remove).unwrap();
            })
            .unwrap();
            let refuses = move |_: Box<dyn FnOnce() + Send>| {
                for mut task in kept.lock().unwrap().drain(..) {
                    let mut context = std::task::Context::from_waker(std::task::Waker::noop());
                    assert!(std::pin::Pin::new(&mut task).poll(&mut context).is_ready());
                }
                Err(std::io::Error::other("no threads here"))
            };
            let crew = Crew::new(&mut net, None, Box::new(refuses), None);
            let error =
                run_concurrent_with(&mut net, Limits::default(), &mut Tally::default(), crew)
                    .expect_err("no worker for Paint");
            assert!(matches!(error, DriverError::ThreadUnavailable { .. }));
            let expected = if takes_the_idle_car {
                vec![]
            } else {
                vec![(crush, busy_id)]
            };
            assert_eq!(net.holds, expected);
        }
    }

    /// Where a run's instant ends a step, what the net holds still is up to date
    /// before anything lands: `Crush`, whose function takes the clock past the
    /// instant, takes the idle car and then waits for the busy one. The run's
    /// last round, which comes before that landing, works the holds out too.
    #[test]
    fn case_a_a_round_that_the_run_s_instant_ends_checks_after_its_launch() {
        use std::sync::mpsc;
        use std::time::{Duration, SystemTime};

        let hand = crate::ManualTime::new(SystemTime::UNIX_EPOCH);
        let (finished, finish) = mpsc::channel::<()>();
        let finish = Arc::new(Mutex::new(finish));
        let car = |radios: u32| {
            let mut b = NetBuilder::new();
            b.exposed();
            let radio = b.place::<u32>("Radio");
            b.seed(radio, 0..radios);
            let arc = (TakeArc::new(radio).named("radio"),);
            let finish = Arc::clone(&finish);
            b.transition("Remove radio", arc, (), move |_: Lent<u32>| {
                let _ = finish.lock().unwrap().recv();
            });
            b.build().unwrap()
        };
        let mut b = NetBuilder::new();
        let clock = Clock::simulated(SystemTime::UNIX_EPOCH).rate(1.0);
        b.clock(clock.source(hand.clone()));
        let yard = b.place_nested::<Net>("Yard");
        let busy = car(1);
        let busy_id = busy.id();
        b.seed(yard, [car(0), busy]);
        let arc = (TakeArc::new(yard).named("car"),);
        let crush = b
            .transition("Crush", arc, (), move |_: Lent<Net>| {
                hand.move_on(Duration::from_secs(2));
            })
            .auto_concurrency(2)
            .inline()
            .id();
        let mut net = b.build().unwrap();
        let token = net.tokens(yard.id()).last().unwrap().0;
        net.nested_scope(yard.id(), token, |nets| {
            let remove = nets[0].1.transition_named("Remove radio").unwrap();
            nets[0].1.fire(remove).unwrap();
        })
        .unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let noted = Arc::clone(&seen);
        let mut finished = Some(finished);
        net.observe(move |event, way, net| {
            if way.is_empty() && matches!(event, crate::Event::Landed { .. }) {
                noted.lock().unwrap().push(net.holds.clone());
                drop(finished.take());
            }
        });
        let limits = Limits {
            until: Some(SystemTime::UNIX_EPOCH + Duration::from_secs(1)),
            ..Limits::default()
        };
        let summary = run(&mut net, Mode::Concurrent, limits).unwrap();
        assert_eq!(summary.counts.launched, 1);
        assert_eq!(*seen.lock().unwrap(), [[(crush, busy_id)]]);
    }

    /// A try due that gets no worker, with nothing in flight, ends a run
    /// that would launch it, in either mode, in the net run or a net inside
    /// (`firing.md` 27): the error leads down to its net and says that its
    /// firing stays between tries, as it does, and the next run with a
    /// worker to be had launches the try. The run came to rest, saying
    /// nothing.
    #[test]
    fn a_try_due_that_gets_no_worker_ends_the_run() {
        for concurrent in [false, true] {
            for within in [false, true] {
                let case = format!("concurrent {concurrent}, within {within}");
                let mut b = NetBuilder::new();
                b.exposed();
                let jobs = b.place::<u32>("Jobs");
                b.seed(jobs, [1]);
                let tried = AtomicBool::new(false);
                b.transition(
                    "Work",
                    (TakeArc::new(jobs).named("job"),),
                    (),
                    move |_: Lent<u32>| {
                        if tried.swap(true, Ordering::SeqCst) {
                            Ok(())
                        } else {
                            Err(std::io::Error::other("not yet"))
                        }
                    },
                )
                .tries(2)
                .wait_between_tries(crate::Timing::after(Duration::from_secs(10)));
                if within {
                    let inner = std::mem::take(&mut b).build().unwrap();
                    b.exposed();
                    b.subnet_place("Till", inner);
                }
                b.clock(Clock::simulated(nine()));
                let mut net = b.build().unwrap();
                run(&mut net, Mode::Sequential, Limits::default()).unwrap();
                net.advance().unwrap();
                assert_eq!(net.in_flight_summary().between_tries, 1, "{case}");

                let run_it = |net: &mut Net, hire: Hire| {
                    let crew = Crew::new(net, None, hire, None);
                    let mut tally = Tally::default();
                    if concurrent {
                        run_concurrent_with(net, Limits::default(), &mut tally, crew)
                    } else {
                        run_sequential_with(net, Limits::default(), &mut tally, crew)
                    }
                };
                let error = run_it(&mut net, Box::new(no_worker)).expect_err("no worker");
                let DriverError::ThreadUnavailable { summary, error } = error else {
                    panic!("{case}: {error}");
                };
                assert_eq!(summary.counts, Counts::default(), "{case}");
                assert_eq!(error.path.len(), usize::from(within), "{case}");
                assert_eq!(
                    error.names.is_some(),
                    within,
                    "{case}: named from the net run"
                );
                let words = error.to_string();
                assert!(
                    words.contains(
                        "(no threads here), so its firing 1 stays between tries, its next try due; "
                    ),
                    "{case}: {words}"
                );
                assert_eq!(net.in_flight_summary().between_tries, 1, "{case}");
                assert_eq!(net.next_due(), Some(net.now()), "{case}: due still");

                let summary = run_it(&mut net, Box::new(hire)).unwrap();
                assert!(summary.quiesced, "{case}");
                assert_eq!(summary.counts.landed, 1, "{case}");
            }
        }
    }

    /// A run takes over a firing in flight whose transition function the
    /// net started, and leaves to the protocol runner one it launched and
    /// runs itself: the run ends with that one still in flight, and the
    /// runner lands it.
    #[test]
    fn a_run_leaves_a_firing_the_runner_runs_itself_to_it() {
        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("Inbox");
        let out = b.place::<u32>("Out");
        b.seed(inbox, [1, 2]);
        let copy = b
            .transition(
                "Copy",
                (TakeArc::new(inbox).named("inbox"),),
                (out.named("out").passing_on("inbox"),),
                |n: Lent<u32>| (n.pass_on(),),
            )
            .auto_concurrency(2)
            .real_time_limit(Duration::from_millis(200))
            .id();
        let mut net = b.build().unwrap();

        let held = net.launch_by_hand(copy).unwrap();
        let summary = run(&mut net, Mode::Concurrent, Limits::default()).unwrap();
        assert_eq!(summary.counts.landed, 1, "the second token's firing");
        assert_eq!(net.in_flight(), [copy], "the runner's own is left to it");
        net.land(held.run()).unwrap();
        assert_eq!(net.count(out.id()), 2);
    }

    /// `count` independent transitions, `Work0`, `Work1`, ..., each with
    /// one token, each transition function holding `hold`, each with
    /// real-time limit `limit`.
    fn independent(count: usize, hold: Duration, limit: Duration) -> Net {
        let mut b = NetBuilder::new();
        for i in 0..count {
            let inbox = b.place::<usize>(format!("In{i}"));
            let out = b.place::<usize>(format!("Out{i}"));
            b.seed(inbox, [i]);
            b.transition(
                format!("Work{i}"),
                (TakeArc::new(inbox).named("inbox"),),
                (out.named("out").passing_on("inbox"),),
                move |n: Lent<usize>| {
                    thread::sleep(hold);
                    (n.pass_on(),)
                },
            )
            .real_time_limit(limit);
        }
        b.build().unwrap()
    }

    /// A thread the system refuses while a transition function of the run
    /// is in flight is a wait, as if the limit were reached: each launches
    /// once a firing has landed, on the worker its function's return freed,
    /// so none is launched to wait and none runs out of time.
    #[test]
    fn a_thread_refused_while_a_transition_function_is_in_flight_is_a_wait() {
        let mut net = independent(3, Duration::from_millis(40), Duration::from_millis(70));
        let mut started = 0;
        let one_worker: Hire = Box::new(move |work| {
            started += 1;
            if started > 1 {
                return Err(std::io::Error::other("no more threads"));
            }
            hire(work)
        });
        let mut tally = Tally::default();
        let limit = NonZeroUsize::new(4);

        let crew = Crew::new(&mut net, limit, one_worker, None);
        let summary = run_concurrent_with(&mut net, Limits::default(), &mut tally, crew)
            .expect("a refusal with a function in flight is a wait");

        assert!(summary.quiesced);
        assert_eq!(summary.counts.landed, 3);
        assert_eq!(summary.counts.failed, 0, "no function was left waiting");
    }

    /// A try due after one the system refuses a worker, while a function
    /// counts, launches in the same round where its function needs no
    /// thread (`firing.md` 15, 27): here `Ring`'s, inline, which lets
    /// `Slow` go on and the system give workers again. Held back, the run
    /// would wait for `Slow` for good.
    #[test]
    fn a_try_refused_a_worker_holds_back_no_try_due_that_needs_none() {
        let hand = crate::ManualTime::new(std::time::SystemTime::UNIX_EPOCH);
        let (lets_go, goes_on) = mpsc::channel::<()>();
        let goes_on = Mutex::new(goes_on);
        let rang = Arc::new(AtomicBool::new(false));
        let mut b = NetBuilder::new();
        b.clock(crate::Clock::real().source(hand.clone()));
        let slow = b.place::<u32>("Slow in");
        b.seed(slow, [1]);
        let slow = b
            .transition(
                "Slow",
                (TakeArc::new(slow).named("n"),),
                (),
                move |_: Lent<u32>| {
                    let _ = goes_on
                        .lock()
                        .unwrap()
                        .recv_timeout(Duration::from_secs(20));
                },
            )
            .id();
        let mut tried = Vec::new();
        for (name, after) in [("Charge", 1), ("Ring", 2)] {
            let from = b.place::<u32>(format!("{name} in"));
            b.seed(from, [1]);
            let calls = std::sync::atomic::AtomicUsize::new(0);
            let (rings, lets_go) = (Arc::clone(&rang), lets_go.clone());
            let mut made = b.transition(
                name,
                (TakeArc::new(from).named("n"),),
                (),
                move |_: Lent<u32>| {
                    if calls.fetch_add(1, Ordering::SeqCst) == 0 {
                        return Err(std::io::Error::other("failed at first"));
                    }
                    if name == "Ring" {
                        rings.store(true, Ordering::SeqCst);
                        lets_go.send(()).unwrap();
                    }
                    Ok(())
                },
            );
            made.tries(2)
                .wait_between_tries(crate::Timing::after(Duration::from_secs(after)));
            if name == "Ring" {
                made.inline();
            }
            tried.push(made.id());
        }
        let mut net = b.build().unwrap();
        let (tells, returned) = mpsc::channel();
        net.wake_on_return(move || {
            let _ = tells.send(());
        });
        for transition in tried {
            let firing = net.fire(transition).unwrap().expect("named");
            if !firing.is_between_tries() {
                returned
                    .recv_timeout(Duration::from_secs(20))
                    .expect("the first try returns");
                net.catch_up().unwrap();
            }
            assert!(firing.is_between_tries());
        }
        net.fire(slow).unwrap();
        hand.move_on(Duration::from_secs(5));

        let gives = Arc::clone(&rang);
        let hires: Hire = Box::new(move |work| {
            if gives.load(Ordering::SeqCst) {
                hire(work)
            } else {
                no_worker(work)
            }
        });
        let mut tally = Tally::default();
        let crew = Crew::new(&mut net, None, hires, None);
        let summary =
            run_concurrent_with(&mut net, Limits::default(), &mut tally, crew).expect("runs on");
        assert!(summary.quiesced);
        assert_eq!(summary.counts.landed, 3);
    }

    /// With no call counting, a try due that gets no worker ends the run in
    /// either mode, as often as it is made, and `Ring`'s, inline and due
    /// after it, waits behind it (`firing.md` 27). With a worker to be had
    /// both launch, the earliest due first.
    #[test]
    fn a_try_refused_a_worker_with_no_call_counting_holds_back_those_due_after_it() {
        for concurrent in [false, true] {
            let hand = crate::ManualTime::new(std::time::SystemTime::UNIX_EPOCH);
            let told = Arc::new(Mutex::new(Vec::new()));
            let mut b = NetBuilder::new();
            b.clock(crate::Clock::real().source(hand.clone()));
            for (name, after) in [("Charge", 1), ("Ring", 2)] {
                let from = b.place::<u32>(format!("{name} in"));
                b.seed(from, [1]);
                let calls = std::sync::atomic::AtomicUsize::new(0);
                let mut made = b.transition(
                    name,
                    (TakeArc::new(from).named("n"),),
                    (),
                    move |_: Lent<u32>| match calls.fetch_add(1, Ordering::SeqCst) {
                        0 => Err(std::io::Error::other("failed at first")),
                        _ => Ok(()),
                    },
                );
                made.tries(2)
                    .wait_between_tries(crate::Timing::after(Duration::from_secs(after)));
                if name == "Ring" {
                    made.inline();
                }
            }
            let mut net = b.build().unwrap();
            let once = net.step().unwrap();
            net.wait_through(&once, false, &mut Vec::new()).unwrap();
            assert!(once.iter().all(Firing::is_between_tries), "{concurrent}");
            hand.move_on(Duration::from_secs(5));
            let tells = Arc::clone(&told);
            net.observe(move |event, _, _| {
                if let crate::Event::TryLaunched { transition, .. } = event {
                    tells.lock().unwrap().push(transition.0);
                }
            });

            let run_it = |net: &mut Net, hire: Hire| {
                let crew = Crew::new(net, None, hire, None);
                let mut tally = Tally::default();
                if concurrent {
                    run_concurrent_with(net, Limits::default(), &mut tally, crew)
                } else {
                    run_sequential_with(net, Limits::default(), &mut tally, crew)
                }
            };
            for _ in 0..2 {
                let error = run_it(&mut net, Box::new(no_worker)).expect_err("no worker");
                let DriverError::ThreadUnavailable { error, .. } = error else {
                    panic!("{concurrent}: {error}");
                };
                assert_eq!(error.name, "Charge", "{concurrent}");
                assert!(told.lock().unwrap().is_empty(), "{concurrent}");
                assert_eq!(net.in_flight_summary().between_tries, 2, "{concurrent}");
            }
            run_it(&mut net, Box::new(hire)).unwrap();
            assert_eq!(*told.lock().unwrap(), [0, 1], "{concurrent}");
        }
    }

    /// Two transitions on threads, `First` and `Second`, one token each,
    /// each transition function waiting for its own channel to say go.
    fn gated() -> (Net, [TransitionId; 2], [mpsc::Sender<()>; 2]) {
        let mut b = NetBuilder::new();
        let mut ids = Vec::new();
        let mut gates = Vec::new();
        for name in ["First", "Second"] {
            let inbox = b.place::<u32>(format!("{name}In"));
            let out = b.place::<u32>(format!("{name}Out"));
            b.seed(inbox, [0]);
            let (go, wait) = mpsc::channel::<()>();
            let wait = Mutex::new(wait);
            ids.push(
                b.transition(
                    name,
                    (TakeArc::new(inbox).named("inbox"),),
                    (out.named("out").passing_on("inbox"),),
                    move |n: Lent<u32>| {
                        let _ = wait.lock().unwrap().recv_timeout(Duration::from_secs(20));
                        (n.pass_on(),)
                    },
                )
                .id(),
            );
            gates.push(go);
        }
        let [first, second] = ids[..] else {
            unreachable!("two transitions")
        };
        let [go_first, go_second]: [mpsc::Sender<()>; 2] = gates.try_into().expect("two gates");
        (b.build().unwrap(), [first, second], [go_first, go_second])
    }

    fn launch(net: &mut Net, crew: &mut Crew, transition: TransitionId) {
        let seat = crew.seat(net, transition).unwrap().expect("a thread");
        let launched = net.launch_on(transition, seat, 0.0).unwrap();
        let firing = net.start(launched);
        crew.launched(net, Way::new(), firing);
    }

    /// A firing whose net another took with its token neither lands nor fails,
    /// and tells the run nothing, so that a run that waits for the other
    /// sleeps: once `Load` has come home, and past its limit.
    #[test]
    fn a_firing_held_by_the_token_of_its_net_wakes_no_run() {
        for (returns, early) in [(true, false), (true, true), (false, false)] {
            let hand = crate::ManualTime::new(SystemTime::UNIX_EPOCH);
            let mut b = NetBuilder::new();
            let ask = b.place::<u32>("Ask");
            b.seed(ask, [1]);
            let (go, wait) = mpsc::channel::<()>();
            let wait = Mutex::new(wait);
            let load = b
                .transition(
                    "Load",
                    (TakeArc::new(ask).named("x"),),
                    (),
                    move |_: Lent<u32>| {
                        let _ = wait.lock().unwrap().recv_timeout(Duration::from_secs(20));
                    },
                )
                .real_time_limit(Duration::from_secs(5))
                .id();
            let player = b.build().unwrap();
            let mut b = NetBuilder::new();
            b.clock(crate::Clock::real().source(hand.clone()));
            b.exposed();
            let waiting = b.place_nested::<Net>("Waiting");
            let lobby = b.place_nested::<Net>("Lobby");
            b.seed(waiting, [player]);
            let (moves, held) = mpsc::channel::<()>();
            let held = Mutex::new(held);
            let assign = b
                .transition(
                    "Assign",
                    (TakeArc::new(waiting).named("x"),),
                    (lobby.named("q").passing_on("x"),),
                    move |x: Lent<Net>| {
                        let _ = held.lock().unwrap().recv_timeout(Duration::from_secs(20));
                        (x.pass_on(),)
                    },
                )
                .id();
            let mut net = b.build().unwrap();
            let token = net.tokens(waiting.id()).next().unwrap().0;
            let loading = net
                .nested_scope(waiting.id(), token, |nets| nets[0].1.fire(load))
                .unwrap()
                .unwrap()
                .expect("named");
            let mut crew = Crew::new(&mut net, None, Box::new(hire), None);
            if early {
                // Come home as a round begins, before a launch of the round
                // takes its net.
                go.send(()).unwrap();
                crew.wait_for_change(None);
                assert_eq!(crew.home.len(), 1);
            }
            launch(&mut net, &mut crew, assign);
            crew.look(&net);
            assert_eq!((crew.airborne.len(), crew.airborne()), (2, 1));
            let of_assign = |crew: &Crew| {
                let left = crew.earliest_out().expect("Assign is out");
                left > Duration::from_secs(60)
            };
            assert!(of_assign(&crew), "no wake at Load's limit");
            if !returns {
                hand.move_on(Duration::from_secs(6));
            } else if !early {
                let (tell, heard) = mpsc::channel();
                assert!(!loading.end.arm(&tell));
                go.send(()).unwrap();
                heard.recv_timeout(Duration::from_secs(20)).unwrap();
            }
            let (mut tally, mut ending) = (Tally::default(), Ending::default());
            assert_eq!(crew.land_tree(&mut net, &mut tally, &mut ending), 0);
            assert!(crew.home.is_empty() && !crew.arm() && !crew.overdue());
            assert!(crew.out_of_time().is_empty() && of_assign(&crew));
            assert_eq!((crew.airborne.len(), crew.airborne()), (2, 1));
            moves.send(()).unwrap();
            crew.wait_for_change(None);
            assert_eq!(crew.land_tree(&mut net, &mut tally, &mut ending), 2);
            assert!(loading.outcome().is_some());
            assert_eq!(tally.landed, if returns { 2 } else { 1 });
            assert_eq!(crew.airborne(), 0);
            let _ = go.send(());
        }
    }

    /// A worker the system refuses a run while a function of the run is in
    /// flight is a thread refused in the net's tree: a call on the net then
    /// waits for a thread too, though the net's own threads would start,
    /// until a call's share is given back.
    #[test]
    fn a_worker_refused_to_a_run_holds_back_the_net_s_own_launches() {
        let (mut net, [first, second], [go_first, go_second]) = gated();
        let two = Launch {
            threads: NonZeroUsize::new(2),
            wait: false,
        };
        let mut crew = Crew::new(&mut net, two.threads, Box::new(hire), None);
        let seat = crew.seat(&net, first).unwrap().expect("a thread");
        let launched = net.launch_on(first, seat, 0.0).unwrap();
        let firing = net.start(launched);
        crew.launched(&net, Way::new(), firing.clone());
        crew.hire = Box::new(no_worker);
        assert!(crew.seat(&net, second).unwrap().is_none(), "a wait");

        assert!(net.is_waiting_for_thread(second));
        let refused = net.fire_with(second, two).unwrap_err();
        assert!(
            matches!(&refused, NetError::WaitingForThread(waiting) if waiting.refused),
            "{refused}"
        );
        go_first.send(()).unwrap();
        net.wait(&[firing]).unwrap();
        assert!(!net.is_waiting_for_thread(second), "First's share is back");
        go_second.send(()).unwrap();
        let firing = net.fire_with(second, two).unwrap().expect("named");
        net.wait(&[firing]).unwrap();
    }

    /// A run that functions the engine abandoned hold up waits no longer
    /// than its instant, once the clock reads it, also with a firing still
    /// in flight, `First` here, which its end then waits for.
    #[test]
    fn a_run_held_up_with_a_firing_in_flight_waits_no_longer_than_its_instant() {
        let (mut net, [first, _], [go_first, _]) = gated();
        let mut crew = Crew::new(&mut net, None, Box::new(hire), None);
        launch(&mut net, &mut crew, first);
        crew.wait_blocked(&net, &[], Some(net.now()), net.now());
        assert!(crew.home.is_empty(), "First's function runs still");
        go_first.send(()).unwrap();
        crew.wait_blocked(&net, &[], None, net.now());
        assert_eq!(crew.home.len(), 1, "with no instant it waits for First");
    }

    /// A concurrent round looks for tries due once its landings are over,
    /// asking nothing after: a try that comes due as the run then waits for
    /// `Slow` wakes it, and so does the run's instant (`time.md` 21), at its
    /// limit on launches too. What
    /// was due at the look wakes nothing: the wait then waits for `Slow`.
    #[test]
    fn a_wait_with_a_firing_in_flight_ends_as_a_try_or_the_run_s_instant_is_due() {
        let (done, ended) = mpsc::channel();
        let waiting = thread::spawn(move || {
            let hand = crate::ManualTime::new(std::time::SystemTime::UNIX_EPOCH);
            let mut b = NetBuilder::new();
            b.clock(crate::Clock::real().source(hand.clone()));
            let orders = b.place::<u32>("Orders");
            b.seed(orders, [7]);
            let charge = b
                .transition(
                    "Charge",
                    (TakeArc::new(orders).named("order"),),
                    (),
                    |_: Lent<u32>| Err::<(), _>(std::io::Error::other("declined")),
                )
                .inline()
                .tries(2)
                .wait_between_tries(crate::Timing::after(Duration::from_secs(5)))
                .id();
            let (lets_go, goes_on) = mpsc::channel::<()>();
            let goes_on = Mutex::new(goes_on);
            let jobs = b.place::<u32>("Jobs");
            b.seed(jobs, [1]);
            let slow = b
                .transition(
                    "Slow",
                    (TakeArc::new(jobs).named("job"),),
                    (),
                    move |_: Lent<u32>| {
                        let _ = goes_on.lock().unwrap().recv();
                    },
                )
                .real_time_limit(Duration::from_secs(600))
                .id();
            let mut net = b.build().unwrap();
            net.fire(charge).unwrap();
            net.fire(slow).unwrap();
            let looked = net.now();
            let mut crew = Crew::new(&mut net, None, Box::new(hire), None);
            let two = looked + Duration::from_secs(2);
            hand.move_on(Duration::from_secs(2));
            crew.wait_in_flight(&net, Some(two), looked);
            crew.wait_at_its_limit(&net, Some(two), looked);
            hand.move_on(Duration::from_secs(3));
            crew.wait_in_flight(&net, None, looked);
            crew.wait_at_its_limit(&net, None, looked);
            // `Slow` is the net's own: a sequential run chooses nothing.
            crew.wait_for_its_own(&net, looked);
            assert!(crew.home.is_empty(), "Slow's function runs still");
            lets_go.send(()).unwrap();
            crew.wait_in_flight(&net, None, net.now());
            assert_eq!(crew.home.len(), 1, "nothing due later: it waits for Slow");
            done.send(()).unwrap();
        });
        ended
            .recv_timeout(Duration::from_secs(20))
            .expect("the wait ends");
        waiting.join().unwrap();
    }

    /// Which net of a [`Kitchen`] a transition is in.
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Where {
        TheNetRun,
        Inside,
        InsideAPassivePlace,
    }

    const WHERE: [Where; 3] = [Where::TheNetRun, Where::Inside, Where::InsideAPassivePlace];

    const MINUTE: Duration = Duration::from_secs(60);

    /// The real-time limit of what a run waits for in a [`Kitchen`], which a
    /// wait with nothing due sooner is for.
    const LIMIT: Duration = Duration::from_secs(600);

    /// What `Work` declares where nothing else matters.
    fn inline(work: &mut crate::TransitionBuilder<'_>) {
        work.inline();
    }

    /// A net to run, and what tells of the run and lets it go on.
    struct Kitchen {
        net: Net,
        hand: crate::ManualTime,
        /// How long each wait of the run is for, as it begins.
        waits: Receiver<Option<Duration>>,
        /// Lets `Mix` go.
        lets_go: Sender<()>,
        /// How many tries `Work` has had.
        tries: Arc<std::sync::atomic::AtomicU32>,
    }

    impl Kitchen {
        /// `Work`, with what `declare` gives it, is declined on its first try,
        /// and between tries; `Mix`, on a thread, is in flight, and
        /// returns once `Work` begins its second try, or is let go. Each is
        /// where it says. `more` adds to the net run. The clock goes by a
        /// source moved by hand.
        fn new(
            work: Where,
            mix: Where,
            declare: impl FnOnce(&mut crate::TransitionBuilder<'_>),
            more: impl FnOnce(&mut NetBuilder),
        ) -> Kitchen {
            let hand = crate::ManualTime::new(std::time::SystemTime::UNIX_EPOCH);
            let (lets_go, goes_on) = mpsc::channel::<()>();
            let goes_on = Mutex::new(goes_on);
            let tries = Arc::new(std::sync::atomic::AtomicU32::new(0));
            let (counts, mixes_on) = (Arc::clone(&tries), lets_go.clone());
            let mut nets = WHERE.map(|_| NetBuilder::new());
            let jobs = nets[work as usize].place::<u32>("Jobs");
            nets[work as usize].seed(jobs, [1]);
            let mut works = nets[work as usize].transition(
                "Work",
                (TakeArc::new(jobs).named("job"),),
                (),
                move |_: Lent<u32>| {
                    if counts.fetch_add(1, Ordering::SeqCst) == 0 {
                        return Err(std::io::Error::other("declined"));
                    }
                    let _ = mixes_on.send(());
                    Ok(())
                },
            );
            works
                .tries(2)
                .wait_between_tries(crate::Timing::after(MINUTE));
            declare(&mut works);
            let bowls = nets[mix as usize].place::<u32>("Bowls");
            nets[mix as usize].seed(bowls, [1]);
            nets[mix as usize]
                .transition(
                    "Mix",
                    (TakeArc::new(bowls).named("bowl"),),
                    (),
                    move |_: Lent<u32>| {
                        let _ = goes_on.lock().unwrap().recv();
                    },
                )
                .real_time_limit(LIMIT);
            let [mut b, inside, passive] = nets;
            more(&mut b);
            b.clock(crate::Clock::real().source(hand.clone()));
            b.subnet_place("Inside", inside.build().unwrap());
            let shelf = b.subnet_place("Shelf", passive.build().unwrap());
            b.stepping(shelf, crate::Stepping::Passive);
            let mut net = b.build().unwrap();
            net.set_thread_limit(NonZeroUsize::new(2).unwrap());
            let (returned, returns) = mpsc::channel();
            net.wake_on_return(move || {
                let _ = returned.send(());
            });
            for (at, name) in [(work, "Work"), (mix, "Mix")] {
                if name == "Mix" && net.in_flight_summary().in_flight > 0 {
                    // `Work`'s first try, on a thread, comes home.
                    returns.recv().unwrap();
                    net.catch_up().unwrap();
                }
                let fire = |net: &mut Net| {
                    let transition = net.transition_named(name).unwrap();
                    net.fire(transition).unwrap().expect("named");
                };
                let place = match at {
                    Where::TheNetRun => {
                        fire(&mut net);
                        continue;
                    }
                    Where::Inside => net.place_named("Inside"),
                    Where::InsideAPassivePlace => net.place_named("Shelf"),
                };
                net.subnet_scope(place.unwrap(), fire).unwrap();
            }
            let waits = hand.hear_waits();
            Kitchen {
                net,
                hand,
                waits,
                lets_go,
                tries,
            }
        }

        /// The run, `mode` and `limits` its own, while `meanwhile`, on this
        /// thread, is told of its waits, moves the time and lets `Mix` go; it
        /// gives up on a run that does not end.
        fn run(
            mut self,
            (mode, limits): (Mode, Limits),
            meanwhile: impl FnOnce(&dyn Fn() -> Option<Duration>, &crate::ManualTime, &dyn Fn()),
        ) -> (Net, Result<RunSummary, DriverError>, u32) {
            let (done, ended) = mpsc::channel();
            let mut net = self.net;
            let running = thread::spawn(move || {
                let ran = run(&mut net, mode, limits);
                let _ = done.send((net, ran));
            });
            let patience = Duration::from_secs(20);
            let waits = std::mem::replace(&mut self.waits, mpsc::channel().1);
            let next = || waits.recv_timeout(patience).expect("the run waits");
            let lets_go = self.lets_go;
            meanwhile(&next, &self.hand, &|| lets_go.send(()).unwrap());
            let (net, ran) = ended.recv_timeout(patience).expect("the run ends");
            running.join().unwrap();
            (net, ran, self.tries.load(Ordering::SeqCst))
        }
    }

    /// Both modes, to the run's end and with its limit on launches spent,
    /// `until` where given.
    fn runs(until: Option<Duration>) -> impl Iterator<Item = (Mode, Limits)> {
        let until = until.map(|at| std::time::SystemTime::UNIX_EPOCH + at);
        [Mode::Sequential, Mode::Concurrent]
            .into_iter()
            .flat_map(move |mode| {
                [None, Some(0)].map(|stop_after_n_firings| {
                    let limits = Limits {
                        stop_after_n_firings,
                        until,
                        ..Limits::default()
                    };
                    (mode, limits)
                })
            })
    }

    /// A run that waits for `Mix` waits no longer than until `Work`'s next
    /// try is due, a minute on, and launches it then (`time.md` 21), whichever
    /// net each is in: were it to sleep on, `Mix`, which waits for that try,
    /// would never return.
    #[test]
    fn a_run_that_waits_for_a_firing_wakes_for_a_try_in_any_net_of_its_tree() {
        for work in WHERE {
            for mix in WHERE {
                for (mode, limits) in runs(None) {
                    let case = format!("{work:?}, {mix:?}, {mode:?}, {limits:?}");
                    let kitchen = Kitchen::new(work, mix, inline, |_| {});
                    let (_, ran, tries) = kitchen.run((mode, limits), |next, hand, _| {
                        assert_eq!(next(), Some(MINUTE), "{case}");
                        hand.move_on(MINUTE);
                    });
                    let summary = ran.unwrap_or_else(|error| panic!("{case}: {error}"));
                    assert_eq!((summary.counts.landed, tries), (2, 2), "{case}");
                }
            }
        }
    }

    /// So it does for the deadline of a firing between tries, which fails
    /// that and ends the run, once `Mix` has landed.
    #[test]
    fn a_run_that_waits_for_a_firing_wakes_for_the_deadline_of_one_between_tries() {
        for work in WHERE {
            for (mode, limits) in runs(None) {
                let case = format!("{work:?}, {mode:?}, {limits:?}");
                let declare = |work: &mut crate::TransitionBuilder<'_>| {
                    work.inline()
                        .wait_between_tries(crate::Timing::after(2 * MINUTE))
                        .net_time_deadline(crate::Timing::after(MINUTE));
                };
                let kitchen = Kitchen::new(work, Where::TheNetRun, declare, |_| {});
                let (net, ran, tries) = kitchen.run((mode, limits), |next, hand, lets_go| {
                    assert_eq!(next(), Some(MINUTE), "{case}");
                    hand.move_on(MINUTE);
                    // It has failed `Work`, and waits for `Mix` alone.
                    assert_eq!(next(), Some(LIMIT - MINUTE), "{case}");
                    lets_go();
                });
                assert!(
                    matches!(&ran, Err(DriverError::FiringFailed { error, .. })
                        if error.kind == crate::FailureKind::DeadlinePassed),
                    "{case}: {ran:?}"
                );
                assert_eq!((net.in_flight_summary().in_flight, tries), (0, 1), "{case}");
            }
        }
    }

    /// On a clock that moves, a run until half a millisecond on sleeps until the
    /// next whole millisecond, and launches what is due then (`time.md` 5).
    #[test]
    fn a_run_that_sleeps_until_the_rounded_instant_launches_what_is_due_then() {
        let milli = Duration::from_millis(1);
        let unlimited = |(_, limits): &(Mode, Limits)| limits.stop_after_n_firings.is_none();
        for (mode, limits) in runs(Some(milli / 2)).filter(unlimited) {
            let case = format!("{mode:?}, {limits:?}");
            let hand = crate::ManualTime::new(std::time::SystemTime::UNIX_EPOCH);
            let mut b = NetBuilder::new();
            b.clock(crate::Clock::real().source(hand.clone()));
            let bells = b.place::<u32>("Bells");
            b.seed(bells, [1]);
            b.transition(
                "Ring",
                (TakeArc::new(bells).named("x"),),
                (),
                |_: Lent<u32>| {},
            )
            .timing(crate::Timing::after(milli))
            .inline();
            let mut net = b.build().unwrap();
            let waits = hand.hear_waits();
            let summary = std::thread::scope(|scope| {
                let running = scope.spawn(|| run(&mut net, mode, limits));
                let left = waits.recv_timeout(Duration::from_secs(60));
                hand.move_on(milli);
                let ran = running.join().unwrap();
                assert_eq!(left.expect("the run waits"), Some(milli), "{case}");
                ran
            });
            let summary = summary.unwrap_or_else(|error| panic!("{case}: {error}"));
            assert_eq!(summary.counts.launched, 1, "{case}");
            assert_eq!(
                summary.reasons,
                [EndReason::InstantReached, EndReason::AtRest],
                "{case}"
            );
        }
    }

    /// A try due after the run's instant does not launch, whether the wait
    /// is for the instant or, with a firing of its own in flight and nothing
    /// to choose, for the try.
    #[test]
    fn a_try_due_after_the_run_s_instant_does_not_launch_as_the_run_waits() {
        for (mode, limits) in runs(Some(MINUTE / 2)) {
            let case = format!("{mode:?}, {limits:?}");
            let kitchen = Kitchen::new(Where::TheNetRun, Where::TheNetRun, inline, |_| {});
            let (net, ran, tries) = kitchen.run((mode, limits), |next, hand, lets_go| {
                assert!(next().is_some(), "{case}");
                hand.move_on(MINUTE);
                // It has looked again, and waits for `Mix`.
                assert_eq!(next(), Some(LIMIT - MINUTE), "{case}");
                lets_go();
            });
            assert!(ran.is_ok(), "{case}: {ran:?}");
            let left = net.in_flight_summary();
            assert_eq!((left.in_flight, left.between_tries, tries), (0, 1, 1));
        }
    }

    /// The clock passes both the instant and the try due then at once, `Mix`
    /// in flight: a sequential run, held by `Mix`, takes no last round, and
    /// names the try; a concurrent one launches it in its last round.
    #[test]
    fn a_try_due_by_an_instant_that_a_firing_holds_the_run_past() {
        for (mode, limits) in runs(Some(MINUTE)) {
            let case = format!("{mode:?}, {limits:?}");
            let held = mode == Mode::Sequential;
            let kitchen = Kitchen::new(Where::TheNetRun, Where::TheNetRun, inline, |_| {});
            let (_, ran, tries) = kitchen.run((mode, limits), |next, hand, lets_go| {
                assert_eq!(next(), Some(MINUTE), "{case}");
                hand.move_on(2 * MINUTE);
                if held {
                    assert_eq!(next(), Some(LIMIT - 2 * MINUTE), "{case}");
                    lets_go();
                }
            });
            let summary = ran.unwrap_or_else(|error| panic!("{case}: {error}"));
            assert_eq!(tries, if held { 1 } else { 2 }, "{case}");
            let named = matches!(&summary.waiting, Some(crate::Waiting::Clock(clock))
                if matches!(clock.what, crate::DueKind::Try(_)));
            assert_eq!(named, held, "{case}: {:?}", summary.waiting);
        }
    }

    /// Both threads are taken as the try comes due, `Stir`'s and `Mix`'s: the
    /// run looks, waits again, and launches it once `Stir` has landed.
    #[test]
    fn a_try_that_comes_due_and_waits_for_a_thread_launches_as_one_is_given_back() {
        for (mode, limits) in runs(None) {
            let case = format!("{mode:?}, {limits:?}");
            let (stirs, stirred) = mpsc::channel::<()>();
            let stirred = Mutex::new(stirred);
            let mut kitchen = Kitchen::new(
                Where::TheNetRun,
                Where::TheNetRun,
                |_| {},
                |b| {
                    let pots = b.place::<u32>("Pots");
                    b.seed(pots, [1]);
                    let take = (TakeArc::new(pots).named("pot"),);
                    b.transition("Stir", take, (), move |_: Lent<u32>| {
                        let _ = stirred.lock().unwrap().recv();
                    })
                    .real_time_limit(LIMIT);
                },
            );
            let stir = kitchen.net.transition_named("Stir").unwrap();
            kitchen.net.fire(stir).unwrap().expect("named");
            let (_, ran, tries) = kitchen.run((mode, limits), |next, hand, _| {
                assert_eq!(next(), Some(MINUTE), "{case}");
                hand.move_on(MINUTE);
                let left = Some(LIMIT - MINUTE);
                assert_eq!(next(), left, "{case}: the try waits for a thread");
                stirs.send(()).unwrap();
            });
            let summary = ran.unwrap_or_else(|error| panic!("{case}: {error}"));
            assert_eq!((summary.counts.landed, tries), (3, 2), "{case}");
        }
    }

    /// With nothing to choose, its limit spent or a firing of its own in
    /// flight, a run wakes for those alone, not as the timed `Ring` comes
    /// due, which it would not fire.
    #[test]
    fn a_run_that_chooses_nothing_as_it_waits_wakes_for_no_timed_transition() {
        for (mode, limits) in runs(None) {
            let spent = limits.stop_after_n_firings.is_some();
            let case = format!("{mode:?}, {limits:?}");
            let kitchen = Kitchen::new(Where::TheNetRun, Where::TheNetRun, inline, |b| {
                let bells = b.place::<u32>("Bells");
                b.seed(bells, [1]);
                let take = (TakeArc::new(bells).named("bell"),);
                b.transition("Ring", take, (), |_: Lent<u32>| {})
                    .inline()
                    .timing(crate::Timing::after(MINUTE / 2));
            });
            let chooses = mode == Mode::Concurrent && !spent;
            let (net, ran, tries) = kitchen.run((mode, limits), |next, hand, _| {
                let half = MINUTE / 2;
                assert_eq!(next(), Some(if chooses { half } else { MINUTE }), "{case}");
                hand.move_on(half);
                assert_eq!(next(), Some(half), "{case}");
                hand.move_on(half);
            });
            assert!(ran.is_ok(), "{case}: {ran:?}");
            let bells = net.count(net.place_named("Bells").unwrap());
            assert_eq!((bells, tries), (usize::from(spent), 2), "{case}");
        }
    }

    /// A run held up by functions the engine abandoned wakes for the
    /// deadline of a firing between tries, in a net inside here, whichever
    /// side of the wait the time comes to it: passed since the round looked,
    /// it is not waited for, and there at the look, it wakes nothing.
    #[test]
    fn a_run_held_up_wakes_for_a_deadline_passed_since_its_round_looked() {
        let (done, ended) = mpsc::channel();
        let waiting = thread::spawn(move || {
            let hand = crate::ManualTime::new(std::time::SystemTime::UNIX_EPOCH);
            let mut till = NetBuilder::new();
            let orders = till.place::<u32>("Orders");
            till.seed(orders, [7]);
            let charge = till
                .transition(
                    "Charge",
                    (TakeArc::new(orders).named("order"),),
                    (),
                    |_: Lent<u32>| Err::<(), _>(std::io::Error::other("declined")),
                )
                .inline()
                .tries(2)
                .wait_between_tries(crate::Timing::after(Duration::from_secs(5)))
                .net_time_deadline(crate::Timing::after(Duration::from_secs(10)))
                .id();
            let mut b = NetBuilder::new();
            b.clock(crate::Clock::real().source(hand.clone()));
            let place = b.subnet_place("Till", till.build().unwrap());
            // `Work`'s function, abandoned, runs until the test ends.
            let (lets_go, goes_on) = mpsc::channel::<()>();
            let goes_on = Mutex::new(goes_on);
            let (begins, begun) = mpsc::channel::<()>();
            let jobs = b.place::<u32>("Jobs");
            b.seed(jobs, [1]);
            let work = b
                .transition(
                    "Work",
                    (TakeArc::new(jobs).named("job"),),
                    (),
                    move |_: Lent<u32>| {
                        begins.send(()).unwrap();
                        let _ = goes_on.lock().unwrap().recv();
                    },
                )
                .real_time_limit(Duration::from_secs(1))
                .switched_off_when_failed(true)
                .id();
            let mut net = b.build().unwrap();
            let deadline = net.now() + Duration::from_secs(10);
            net.subnet_scope(place.id(), |till| till.fire(charge).unwrap())
                .unwrap();
            net.fire(work).unwrap();
            begun.recv().expect("Work's function begins");
            hand.move_on(Duration::from_secs(1));
            net.catch_up().unwrap();
            assert_eq!(net.abandoned().len(), 1);
            let looked = net.now();
            assert_eq!(net.deadline_between_tries_since(looked), Some(deadline));
            hand.move_on(Duration::from_secs(10));
            assert_eq!(net.deadline_between_tries_since(looked), Some(deadline));
            assert_eq!(net.deadline_between_tries_since(net.now()), None);
            let mut crew = Crew::new(&mut net, None, Box::new(hire), None);
            crew.wait_blocked(&net, &[], None, looked);
            // So does a run meant to go on until stopped.
            crew.sleep(&net, &RunSignal::new(), looked, &Tally::default());
            drop(lets_go);
            done.send(()).unwrap();
        });
        ended
            .recv_timeout(Duration::from_secs(20))
            .expect("the wait ends");
        waiting.join().unwrap();
    }

    /// The land phase lands what has come home in the order the firings
    /// were launched: `Second` comes home first and lands second.
    #[test]
    fn the_land_phase_lands_in_the_order_of_launch() {
        let (mut net, [first, second], [go_first, go_second]) = gated();
        net.record_events(true);
        let mut crew = Crew::new(&mut net, NonZeroUsize::new(2), Box::new(hire), None);
        launch(&mut net, &mut crew, first);
        launch(&mut net, &mut crew, second);

        go_second.send(()).unwrap();
        crew.wait_for_change(None);
        assert_eq!(crew.home.len(), 1, "Second came home");
        go_first.send(()).unwrap();
        while crew.home.len() < 2 {
            crew.wait_for_change(None);
            crew.collect();
        }
        net.drain_events().for_each(drop);

        let mut tally = Tally::default();
        let mut ending = Ending::default();
        assert_eq!(crew.land_phase(&mut net, &mut tally, &mut ending), 2);
        assert!(ending.first_failure.is_none());
        let landed: Vec<TransitionId> = net
            .drain_events()
            .filter_map(|event| match event {
                crate::Event::Landed { transition, .. } => Some(transition),
                _ => None,
            })
            .collect();
        assert_eq!(landed, [first, second]);
    }

    /// A transition function's share of the thread limit is held until its
    /// firing lands, not freed as the function comes home: with one thread,
    /// `Second` cannot start while `First`, come home, is still in flight,
    /// and can once the land phase has landed `First`.
    #[test]
    fn a_share_is_held_until_its_firing_lands() {
        let (mut net, [first, second], [go_first, _go_second]) = gated();
        let mut crew = Crew::new(&mut net, NonZeroUsize::new(1), Box::new(hire), None);
        launch(&mut net, &mut crew, first);
        assert!(!crew.can_start(&net, second), "the one thread is in use");

        go_first.send(()).unwrap();
        crew.wait_for_change(None);
        assert_eq!(crew.home.len(), 1, "First came home");
        assert_eq!(net.in_flight(), [first], "First has not landed");
        assert!(!crew.can_start(&net, second), "First's share is held");
        assert_eq!(
            net.threads_in_use().values().sum::<u64>(),
            1,
            "and the net says so too"
        );

        let mut tally = Tally::default();
        let mut ending = Ending::default();
        crew.land_phase(&mut net, &mut tally, &mut ending);
        assert!(net.in_flight().is_empty());
        assert!(
            crew.thread_limit.in_use().is_empty(),
            "freed once, not twice"
        );
        assert!(crew.can_start(&net, second), "free once First has landed");
    }

    /// A function the engine abandoned counts against the run's thread limit
    /// until its return is told, not as its thread comes free: the sweep
    /// that tells its return counts it out.
    #[test]
    fn an_abandoned_function_counts_against_the_run_until_its_return_is_told() {
        let (mut net, [first, second], [go_first, _go_second]) = gated();
        let (returned, heard) = mpsc::channel();
        net.wake_on_return(move || {
            let _ = returned.send(());
        });
        net.fire_with(first, crate::Launch::default())
            .unwrap()
            .expect("named");
        assert_eq!(net.cancel_in_flight().len(), 1);
        let crew = Crew::new(&mut net, NonZeroUsize::new(1), Box::new(hire), None);
        assert!(!crew.can_start(&net, second), "First's function still runs");

        go_first.send(()).unwrap();
        heard.recv_timeout(Duration::from_secs(20)).unwrap();
        assert!(
            !crew.can_start(&net, second),
            "its thread is free, its return not yet told"
        );
        net.sweep_firings();
        assert!(net.abandoned().is_empty(), "the sweep told its return");
        assert!(crew.can_start(&net, second));
    }

    /// What an async function's future holds in the next test: its drop
    /// says it has begun, then waits until the test says go.
    struct HeldAtDrop {
        dropping: mpsc::Sender<()>,
        go: Arc<Mutex<Receiver<()>>>,
    }

    impl Drop for HeldAtDrop {
        fn drop(&mut self) {
            let _ = self.dropping.send(());
            let _ = self
                .go
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(20));
        }
    }

    /// The executor lets go of a task on another thread while the run
    /// looks: from when the task is marked let go of until it has dropped
    /// what it held, the firing is not home, so the run keeps it, and no
    /// wait of the run would block, whichever kind the executor is; once
    /// the task has let go, the run has nothing to wait for, though what
    /// tells of it went elsewhere, and the firing comes home and lands
    /// failed as cancelled, its token back, which ends the run.
    #[test]
    fn a_task_let_go_of_comes_home_once_it_has_let_go_of_its_firing() {
        use std::pin::Pin;
        use std::task::{Context, Waker};

        use crate::{FailureKind, FiringTask, Loan, Spawner};

        for calling_thread in [false, true] {
            let (dropping, began) = mpsc::channel();
            let (go, gone_on) = mpsc::channel();
            let gone_on = Arc::new(Mutex::new(gone_on));
            let mut b = NetBuilder::new();
            let inbox = b.place::<u32>("Inbox");
            b.seed(inbox, [7]);
            let fetch = b
                .transition_async(
                    "Fetch",
                    (TakeArc::new(inbox).named("n"),),
                    (),
                    move |n: Loan<u32>| {
                        let held = HeldAtDrop {
                            dropping: dropping.clone(),
                            go: Arc::clone(&gone_on),
                        };
                        async move {
                            let _held = (held, n);
                            std::future::pending::<()>().await;
                        }
                    },
                )
                .id();
            let mut net = b.build().unwrap();
            let tasks: Arc<Mutex<Vec<FiringTask>>> = Arc::default();
            let keeps = Arc::clone(&tasks);
            let keep = move |task| {
                keeps.lock().unwrap().push(task);
                Ok(())
            };
            net.set_spawner(if calling_thread {
                Spawner::on_calling_thread(keep)
            } else {
                Spawner::on_own_threads(keep)
            })
            .unwrap();

            let mut crew = Crew::new(&mut net, None, Box::new(hire), None);
            let seat = crew.seat(&net, fetch).unwrap().expect("a task");
            let launched = net.launch_on(fetch, seat, 0.0).unwrap();
            let firing = net.start(launched);
            crew.launched(&net, Way::new(), firing.clone());
            let mut task = tasks.lock().unwrap().pop().expect("spawned");
            let polled = Pin::new(&mut task).poll(&mut Context::from_waker(Waker::noop()));
            assert!(polled.is_pending(), "the function waits");
            let letting_go = thread::spawn(move || drop(task));
            began
                .recv_timeout(Duration::from_secs(20))
                .expect("the task drops the future");

            let mut tally = Tally::default();
            let mut ending = Ending::default();
            crew.collect();
            assert!(crew.home.is_empty(), "{calling_thread}: not home yet");
            assert!(crew.would_block().is_none(), "{calling_thread}");
            assert_eq!(crew.land_phase(&mut net, &mut tally, &mut ending), 0);
            assert_eq!(crew.airborne(), 1, "{calling_thread}: the run keeps it");
            assert!(firing.outcome().is_none());

            // A wait of the program's each_round asks to be told in the
            // run's place, and is told as the task lets go.
            let (elsewhere, told) = mpsc::channel();
            assert!(!firing.end.arm(&elsewhere));
            go.send(()).unwrap();
            letting_go.join().unwrap();
            assert_eq!(told.try_recv(), Ok(Ping::Home));
            assert!(crew.arm(), "{calling_thread}: nothing to wait for");
            crew.collect();
            assert_eq!(crew.home.len(), 1, "{calling_thread}: home");
            assert_eq!(crew.land_phase(&mut net, &mut tally, &mut ending), 1);
            assert_eq!(crew.airborne(), 0);
            let Some(Outcome::Failed(failed)) = firing.outcome() else {
                panic!("{calling_thread}: failed, not {:?}", firing.outcome());
            };
            assert_eq!(failed.kind, FailureKind::Cancelled);
            assert!(matches!(
                &ending.first_failure,
                Some(Stopped::Step(StepError::FiringFailed(failed)))
                    if failed.kind == FailureKind::Cancelled
            ));
            assert_eq!(net.count(inbox.id()), 1, "{calling_thread}: its token back");
        }
    }

    /// How many rounds a run of `net` in `mode` until it ends makes: each
    /// round is a piece of work of the net's tree of its own
    /// ([`Tally::begin_round`]), and nothing else the run does begins one.
    fn rounds(net: &mut Net, mode: Mode) -> u64 {
        let before = net.clock.work();
        let summary = run(net, mode, Limits::default()).expect("the run ends");
        assert!(summary.quiesced, "{mode:?}");
        net.clock.work() - before
    }

    /// A round that lands, as it begins, a firing whose transition function
    /// returned before the run, and then launches nothing, nothing changing
    /// after its choice, is the last of a run that ends: a round more would
    /// launch nothing, nothing is in flight and nothing reads external
    /// state. A concurrent run went round once more to find the same. A run
    /// of a net with nothing to do makes one round.
    #[test]
    fn a_round_that_changed_the_net_only_before_its_choice_and_launched_nothing_is_the_last() {
        for mode in [Mode::Sequential, Mode::Concurrent] {
            let mut idle = NetBuilder::new().build().unwrap();
            assert_eq!(rounds(&mut idle, mode), 1, "{mode:?}: nothing to do");

            let mut b = NetBuilder::new();
            let inbox = b.place::<u32>("Inbox");
            let out = b.place::<u32>("Out");
            b.seed(inbox, [1]);
            let copy = b
                .transition(
                    "Copy",
                    (TakeArc::new(inbox).named("inbox"),),
                    (out.named("out").passing_on("inbox"),),
                    |n: Lent<u32>| (n.pass_on(),),
                )
                .id();
            let mut net = b.build().unwrap();
            let (returned, heard) = mpsc::channel();
            net.wake_on_return(move || {
                let _ = returned.send(());
            });
            net.fire(copy).unwrap().expect("named");
            heard
                .recv_timeout(Duration::from_secs(20))
                .expect("Copy's function returns");

            assert_eq!(rounds(&mut net, mode), 1, "{mode:?}");
            assert_eq!(net.count(out.id()), 1, "{mode:?}: Copy landed");
        }
    }

    /// A run at rest about to end goes on at once where a change since its
    /// round lets something launch, once only until a round launches, lands
    /// or fails something: on a clock that stands still, with `until` or
    /// without, and on one that moves with nothing timed to sleep for.
    /// Here no round came first, so the net as it stands is the change.
    #[test]
    fn a_run_about_to_end_goes_on_once_until_a_round_does_something() {
        let nine = SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000);
        let still = Clock::simulated(nine);
        let moving = Clock::simulated(nine)
            .rate(1.0)
            .source(crate::ManualTime::new(nine));
        for (case, clock, until) in [
            ("still", still.clone(), None),
            ("still, until", still, Some(nine + Duration::from_secs(60))),
            ("moving", moving, None),
        ] {
            let mut b = NetBuilder::new();
            b.clock(clock);
            let inbox = b.place::<u32>("Inbox");
            b.seed(inbox, [1]);
            b.transition(
                "Take",
                (TakeArc::new(inbox).named("n"),),
                (),
                |_: Lent<u32>| {},
            )
            .inline();
            let mut net = b.build().unwrap();
            let mut crew = Crew::new(&mut net, None, Box::new(hire), None);
            let mut tally = Tally::default();
            let limits = Limits {
                until,
                ..Limits::default()
            };
            let since = net.now();
            let mut at_rest =
                |net: &mut Net, tally: &Tally| go_on_at_rest(net, limits, &mut crew, tally, since);
            assert!(at_rest(&mut net, &tally), "{case}: Take can launch");
            assert!(!at_rest(&mut net, &tally), "{case}: it ends");
            tally.landed += 1;
            assert!(
                at_rest(&mut net, &tally),
                "{case}: once a round did something"
            );
        }
    }

    /// A car whose `Wash` waits for the thread that `Mix` of the yard has. The
    /// tree is given another thread after the run's round looked, just as the
    /// run is about to say why it ends: it goes on (`firing.md` 36).
    #[test]
    fn r25_a_run_goes_on_if_a_thread_is_free_again_as_it_would_end() {
        for concurrent in [false, true] {
            let gate = Arc::new((Mutex::new(false), std::sync::Condvar::new()));
            let mut car = NetBuilder::new();
            let left = car.place::<u32>("Left");
            car.seed(left, [1]);
            let one = (TakeArc::new(left).named("x"),);
            car.transition("Wash", one, (), |_: Lent<u32>| {});
            let mut b = NetBuilder::new();
            let cars = b.place_nested::<Net>("Cars");
            b.seed(cars, [car.build().unwrap()]);
            let mixes = b.place::<u32>("Mixes");
            b.seed(mixes, [1]);
            let held = Arc::clone(&gate);
            let one = (TakeArc::new(mixes).named("x"),);
            let mix = b.transition("Mix", one, (), move |_: Lent<u32>| {
                let (open, opened) = &*held;
                drop(opened.wait_while(open.lock().unwrap(), |open| !*open));
            });
            let mix = mix.id();
            let mut net = b.build().unwrap();
            net.set_thread_limit(NonZeroUsize::MIN);
            net.fire(mix).unwrap();
            let (car, _) = net.tokens(cars.id()).next().unwrap();
            let run = |car: &mut Net, frees: bool| {
                let mut tally = Tally::default();
                let mut crew = Crew::new(car, None, Box::new(hire), None);
                if frees {
                    let two = NonZeroUsize::new(2).unwrap();
                    crew.about_to_end = Some(Box::new(move |net| net.state_threads(two)));
                }
                let limits = Limits::default();
                match concurrent {
                    true => run_concurrent_with(car, limits, &mut tally, crew),
                    false => run_sequential_with(car, limits, &mut tally, crew),
                }
                .unwrap()
            };
            let of_the_car = |net: &mut Net, frees| {
                net.nested_scope(cars.id(), car, |nets| run(nets[0].1, frees))
                    .unwrap()
            };
            let waits = of_the_car(&mut net, false);
            assert_eq!(waits.reasons, [EndReason::Waiting]);
            let goes_on = of_the_car(&mut net, true);
            assert_eq!(goes_on.reasons, [EndReason::AtRest]);
            assert_eq!(goes_on.counts.landed, 1);
            let (open, opened) = &*gate;
            *open.lock().unwrap() = true;
            opened.notify_all();
        }
    }

    /// What the thread limit tells: the limit, the threads in use by
    /// `per_thread`, and whether a transition waits for a thread, firable
    /// and able to launch but for the limit. An inline transition never
    /// waits for one, and a firing landed frees its share.
    #[test]
    fn the_crew_tells_the_thread_limit_the_threads_in_use_and_who_waits_for_a_thread() {
        use std::collections::BTreeMap;
        use std::num::NonZeroU32;

        // A and B, two to a thread, B with two tokens and room for both;
        // C inline; D one to a thread.
        let mut b = NetBuilder::new();
        let mut ids = Vec::new();
        for (name, tokens, per_thread) in [
            ("A", 1, Some(2)),
            ("B", 2, Some(2)),
            ("C", 1, None),
            ("D", 1, Some(1)),
        ] {
            let inbox = b.place::<u32>(format!("{name}In"));
            b.seed(inbox, 0..tokens);
            let mut transition = b.transition(
                name,
                (TakeArc::new(inbox).named("inbox"),),
                (),
                |_: Lent<u32>| thread::sleep(Duration::from_millis(20)),
            );
            transition.auto_concurrency(tokens);
            match per_thread {
                Some(per_thread) => transition.per_thread(per_thread),
                None => transition.inline(),
            };
            ids.push(transition.id());
        }
        let [a, b_, c, d] = ids[..] else {
            unreachable!("four transitions")
        };
        let mut net = b.build().unwrap();
        let mut crew = Crew::new(&mut net, NonZeroUsize::new(1), Box::new(hire), None);
        let two = NonZeroU32::new(2).unwrap();
        let waiting = |net: &Net, crew: &Crew| {
            [a, b_, c, d].map(|transition| net.waits_for_thread(transition, &crew.thread_limit))
        };

        assert_eq!(crew.thread_limit.limit().get(), 1);
        assert_eq!(waiting(&net, &crew), [false; 4], "nothing in use");
        launch(&mut net, &mut crew, a);
        assert_eq!(crew.thread_limit.in_use(), BTreeMap::from([(two, 1)]));
        assert_eq!(
            waiting(&net, &crew),
            [false, false, false, true],
            "a half is in use: another half fits, a whole thread does not"
        );
        launch(&mut net, &mut crew, b_);
        assert_eq!(crew.thread_limit.in_use(), BTreeMap::from([(two, 2)]));
        assert_eq!(
            waiting(&net, &crew),
            [false, true, false, true],
            "the thread is full: B's second waits, inline C never does, \
             and A is not enabled"
        );

        let mut tally = Tally::default();
        let mut ending = Ending::default();
        assert!(crew.land_all(&mut net, &mut tally, &mut ending).is_none());
        assert!(ending.first_failure.is_none());
        assert_eq!(
            crew.thread_limit.in_use(),
            BTreeMap::new(),
            "every share freed"
        );
        assert_eq!(waiting(&net, &crew), [false; 4], "the thread is free");
    }

    /// A sequential round, of a run to its end or until stopped, chooses
    /// nothing while a firing of the net run is in flight, whoever launched
    /// it: `Charge`, fired by the program and taken over, its function held
    /// until the test says go, holds `Pack` back until it has landed.
    #[test]
    fn a_sequential_round_chooses_nothing_while_a_firing_of_its_net_is_in_flight() {
        let (go, wait) = mpsc::channel::<()>();
        let wait = Mutex::new(wait);
        let mut b = NetBuilder::new();
        let orders = b.place::<u32>("Orders");
        let paid = b.place::<u32>("Paid");
        let boxes = b.place::<u32>("Boxes");
        let packed = b.place::<u32>("Packed");
        b.seed(orders, [1]);
        b.seed(boxes, [3]);
        let charge = b
            .transition(
                "Charge",
                (TakeArc::new(orders).named("order"),),
                (paid.named("paid").passing_on("order"),),
                move |order: Lent<u32>| {
                    let _ = wait.lock().unwrap().recv_timeout(Duration::from_secs(20));
                    (order.pass_on(),)
                },
            )
            .id();
        b.transition(
            "Pack",
            (TakeArc::new(boxes).named("box"),),
            (packed.named("packed").passing_on("box"),),
            |packing: Lent<u32>| (packing.pass_on(),),
        )
        .inline();
        let mut net = b.build().unwrap();
        net.fire(charge).unwrap().expect("named");
        let mut crew = Crew::new(&mut net, None, Box::new(hire), None);
        let (mut tally, mut ending) = (Tally::default(), Ending::default());

        let (landed, fired) = sequential_round(
            &mut net,
            &mut crew,
            (Limits::default(), false),
            &mut tally,
            &mut ending,
        )
        .unwrap();
        assert_eq!(landed, 0);
        assert!(matches!(fired, Fired::InFlight), "Charge is in flight");
        assert_eq!(net.count(packed.id()), 0, "Pack waits");

        go.send(()).unwrap();
        crew.wait_for_change(None);
        let (landed, fired) = sequential_round(
            &mut net,
            &mut crew,
            (Limits::default(), false),
            &mut tally,
            &mut ending,
        )
        .unwrap();
        assert_eq!(landed, 1, "Charge landed first");
        assert!(matches!(fired, Fired::Moved));
        assert_eq!((net.count(paid.id()), net.count(packed.id())), (1, 1));
    }

    /// A worker's life, kept unstarted.
    type Life = Box<dyn FnOnce() + Send>;

    /// What starts a crew's workers held back: each worker's life is kept
    /// in `kept`, unstarted, until the test runs it, as a thread the system
    /// has not yet run.
    fn held_back(kept: &Arc<Mutex<Vec<Life>>>) -> Hire {
        let kept = Arc::clone(kept);
        Box::new(move |life| {
            kept.lock().unwrap().push(life);
            Ok(())
        })
    }

    /// `Work`, on a thread, takes the job and counts in `called` each call
    /// of its function; it has a real-time limit of 30 s, counted on `hand`,
    /// and is `switched_off` when its firing fails, as said.
    fn job_shop(
        hand: &crate::ManualTime,
        called: &Arc<std::sync::atomic::AtomicUsize>,
        switched_off: bool,
    ) -> (Net, TransitionId) {
        let counted = Arc::clone(called);
        let mut b = NetBuilder::new();
        b.clock(Clock::real().source(hand.clone()));
        let jobs = b.place::<u32>("Jobs");
        let done = b.place::<u32>("Done");
        b.seed(jobs, [1]);
        let work = b
            .transition(
                "Work",
                (TakeArc::new(jobs).named("job"),),
                (done.named("done").passing_on("job"),),
                move |job: Lent<u32>| {
                    counted.fetch_add(1, Ordering::SeqCst);
                    (job.pass_on(),)
                },
            )
            .real_time_limit(Duration::from_secs(30))
            .switched_off_when_failed(switched_off)
            .id();
        let mut net = b.build().unwrap();
        net.record_events(true);
        (net, work)
    }

    fn nine() -> std::time::SystemTime {
        std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_003_600)
    }

    /// A firing the crew launched, cancelled before its worker called the
    /// function, abandons it, as one handed to a thread has begun: the net
    /// launches nothing until the worker, run at last, lets go of it
    /// uncalled, and the next call tells the return.
    #[test]
    fn a_crew_s_firing_cancelled_before_its_worker_called_the_function_abandons_it() {
        use crate::{Event, FailureKind};

        let hand = crate::ManualTime::new(nine());
        let called = Arc::default();
        let (mut net, work) = job_shop(&hand, &called, false);
        let kept = Arc::default();
        let mut crew = Crew::new(&mut net, None, held_back(&kept), None);
        launch(&mut net, &mut crew, work);
        assert_eq!(kept.lock().unwrap().len(), 1, "its worker is held back");

        let ended = net.cancel_in_flight();
        assert_eq!(ended.len(), 1);
        let failed: Vec<(FailureKind, bool)> = net
            .drain_events()
            .filter_map(|event| match event {
                Event::Failed {
                    kind, abandoned, ..
                } => Some((kind, abandoned)),
                _ => None,
            })
            .collect();
        assert_eq!(failed, [(FailureKind::Cancelled, true)]);
        assert_eq!(net.abandoned().len(), 1);
        assert!(matches!(
            net.fire(work),
            Err(NetError::FunctionStillRunning(_))
        ));

        // The crew gone, its worker, run at last, lets go and goes home.
        drop(crew);
        for life in std::mem::take(&mut *kept.lock().unwrap()) {
            life();
        }
        net.catch_up().unwrap();
        assert!(
            net.drain_events()
                .any(|event| matches!(event, Event::FunctionReturned { .. }))
        );
        assert!(net.abandoned().is_empty());
        assert_eq!(called.load(Ordering::SeqCst), 0, "never called");
        assert!(net.fire(work).unwrap().is_some(), "launches again");
    }

    /// A concurrent run's firing runs out of time before its worker calls
    /// the function, and its transition is switched off when it fails: the
    /// run waits for the function's return, as for any abandoned function,
    /// and ends once the worker has let go of it, having told the return.
    #[test]
    fn a_run_waits_for_its_worker_to_let_go_of_a_function_switched_off_when_it_failed() {
        use crate::Event;

        let hand = crate::ManualTime::new(nine());
        let called = Arc::default();
        let (mut net, work) = job_shop(&hand, &called, true);
        let (tell, heard) = mpsc::channel();
        let _ = net.observe(move |event, _, _| {
            // A helper that has stopped listening has gone.
            let _ = match event {
                Event::Launched { .. } => tell.send("launched"),
                Event::Failed { .. } => tell.send("failed"),
                _ => Ok(()),
            };
        });
        let kept: Arc<Mutex<Vec<Life>>> = Arc::default();
        let crew = Crew::new(&mut net, None, held_back(&kept), None);
        let (moved, lives) = (hand.clone(), Arc::clone(&kept));
        let helper = thread::spawn(move || {
            let patience = Duration::from_secs(20);
            assert_eq!(heard.recv_timeout(patience), Ok("launched"));
            moved.move_on(Duration::from_secs(31));
            assert_eq!(heard.recv_timeout(patience), Ok("failed"));
            // The worker, run at last, lets go of the function uncalled,
            // and waits for its next transition function until the crew is
            // gone.
            let life = lives.lock().unwrap().pop().expect("a worker held back");
            life();
        });
        let mut tally = Tally::default();
        let summary = run_concurrent_with(&mut net, Limits::default(), &mut tally, crew)
            .expect("a failure that switches its transition off ends no run");
        helper.join().unwrap();
        assert_eq!(summary.counts.failed, 1);
        assert_eq!(called.load(Ordering::SeqCst), 0, "never called");
        let told: Vec<&str> = net
            .drain_events()
            .filter_map(|event| match event {
                Event::Failed { .. } => Some("Failed"),
                Event::Switched { .. } => Some("Switched"),
                Event::FunctionReturned { .. } => Some("FunctionReturned"),
                _ => None,
            })
            .collect();
        assert_eq!(told, ["Failed", "Switched", "FunctionReturned"]);
        assert!(!net.is_switched_on(work));
        assert!(net.abandoned().is_empty());
    }

    /// What `File`'s function fails with: its words, which the first read
    /// says it reached on `reached` and waits for `display` to give. The
    /// net first reads them as it asks whether the failure passes the
    /// function's refused write on, once the function is marked returned
    /// and before its result reaches the net.
    struct HeldWords {
        reached: Mutex<Option<Sender<()>>>,
        display: crate::test_support::Gate,
    }

    impl std::fmt::Debug for HeldWords {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("HeldWords")
        }
    }

    impl std::fmt::Display for HeldWords {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            let reached = self.reached.lock().unwrap().take();
            if let Some(reached) = reached {
                reached.send(()).unwrap();
                self.display.pass();
            }
            f.write_str("the pen broke")
        }
    }

    impl std::error::Error for HeldWords {}

    /// A cancel of what is in flight reaches a firing a run's worker runs,
    /// its function, which went on from a refused write and failed, marked
    /// returned and its result not yet with the net: the function is not
    /// abandoned, and the cancel tells the refused write after itself, the
    /// function's own failure its source, as it would had the result come.
    #[test]
    fn a_cancel_that_finds_a_worker_s_function_returned_tells_what_it_came_to() {
        use crate::{Event, FailureKind, PassOn};

        let mut b = NetBuilder::new();
        let orders = b.place::<String>("Orders In");
        b.place::<String>("Notes");
        b.port(orders);
        let unit = b.build().unwrap();
        let mut b = NetBuilder::new();
        let field = b.place_nested::<Net>("Field");
        b.seed(field, [unit]);
        let (reach, reached) = mpsc::channel();
        let reach = Mutex::new(Some(reach));
        let display = crate::test_support::Gate::default();
        let words = display.clone();
        let file = b
            .transition(
                "File",
                (TakeArc::new(field).reaching(["Orders In"]).named("unit"),),
                (field.named("back").passing_on("unit"),),
                move |unit: Lent<Net>| -> Result<(PassOn<Net>,), HeldWords> {
                    let carried = unit.net();
                    let notes = carried.place_ref::<String>("Notes").unwrap();
                    assert!(carried.put(notes, "Forged".to_owned()).is_err());
                    Err(HeldWords {
                        reached: Mutex::new(reach.lock().unwrap().take()),
                        display: words.clone(),
                    })
                },
            )
            .id();
        let mut net = b.build().unwrap();
        net.record_events(true);
        let (tell, returned) = mpsc::channel();
        net.wake_on_return(move || {
            let _ = tell.send(());
        });
        let mut crew = Crew::new(&mut net, None, Box::new(hire), None);
        launch(&mut net, &mut crew, file);
        reached
            .recv_timeout(Duration::from_secs(20))
            .expect("the net reads its words");

        let ended = net.cancel_in_flight();
        assert_eq!(ended.len(), 1);
        let Some(Outcome::Failed(failed)) = ended[0].outcome() else {
            panic!("cancelled, not {:?}", ended[0].outcome());
        };
        assert_eq!(failed.kind, FailureKind::Cancelled);
        let later = failed.later.as_ref().expect("the refused write follows");
        assert!(
            matches!(
                later.error.downcast_ref::<NetError>(),
                Some(NetError::EncapsulatedNet { .. })
            ),
            "{later}"
        );
        assert_eq!(
            std::error::Error::source(&*failed.error).map(ToString::to_string),
            Some("the pen broke".to_owned()),
            "the function's own failure is the cancel's source"
        );
        assert!(net.abandoned().is_empty(), "nothing runs on");

        display.open();
        returned
            .recv_timeout(Duration::from_secs(20))
            .expect("the worker hands its result on");
        net.catch_up().unwrap();
        let told: Vec<(String, bool)> = net
            .drain_events()
            .filter_map(|event| match event {
                Event::Failed {
                    error, abandoned, ..
                } => Some((error, abandoned)),
                Event::FunctionReturned { .. } => panic!("nothing ran on: {event:?}"),
                _ => None,
            })
            .collect();
        assert_eq!(told, [(failed.error_text(), false)]);
        assert_eq!(net.count(field.id()), 1, "the unit is back");
        drop(crew);
    }
}
