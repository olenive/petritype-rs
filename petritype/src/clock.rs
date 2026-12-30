//! A net's clock, and the source of real time it reads.
//!
//! Every tree of nets has one clock, chosen when the outermost net is made
//! ([`NetBuilder::clock`](crate::NetBuilder::clock)): real, following the
//! time of day, or simulated, from a start, at a rate, moved forward by
//! [`advance`](Net::advance) and, where it stands still, by a run until an
//! instant ([`Limits::until`](crate::drivers::Limits::until)), of the outermost
//! net or of a net inside it. Every instant a net tells is on it, a whole
//! millisecond. Real time is read from a [`RealTime`], the machine's unless
//! the clock is given another, such as a [`ManualTime`] a test moves by
//! hand: the clock's own reading, the real-time limits, the time a
//! transition function has left and the pace of a run all read it, and
//! nothing in the engine reads the machine's clock for a net otherwise.
//!
//! The types the instants are: std's, or in a browser, which has none std
//! can read, the page's through `web-time`.

use std::num::{NonZeroU64, NonZeroUsize};
use std::ops::RangeInclusive;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, TryRecvError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

#[cfg(not(target_arch = "wasm32"))]
pub(crate) use std::time::Instant;
#[cfg(not(target_arch = "wasm32"))]
pub use std::time::SystemTime;
#[cfg(target_arch = "wasm32")]
pub(crate) use web_time::Instant;
#[cfg(target_arch = "wasm32")]
pub use web_time::SystemTime;

use crate::error::{DueFirst, NetError, PathStep};
use crate::exact_fraction::Fraction;
use crate::ids::{NetId, TransitionId};
use crate::net::Net;
use crate::thread_limit::{Call, InUse, Stand, Stands};

// ----- the source of real time ----------------------------------------------

/// A source of real time: the time of day, and how much real time has
/// passed, which never goes back.
///
/// A net's [`Clock`] reads real time from one: the machine's
/// ([`RealTime::machine`], what a clock reads unless it is given another),
/// or a [`ManualTime`] a test moves by hand. The real-time limit of a firing
/// and the time it has left, the pace of a run and the wake of a run for a
/// time read the same source. A clone is the same source.
///
/// ```
/// use std::time::{Duration, SystemTime};
/// use petritype::{ManualTime, RealTime};
///
/// let start = SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000);
/// let hand = ManualTime::new(start);
/// let source = RealTime::from(hand.clone());
/// hand.move_on(Duration::from_secs(25));
/// assert_eq!(source.time_of_day(), start + Duration::from_secs(25));
/// assert_eq!(source.elapsed(), Duration::from_secs(25));
/// ```
#[derive(Clone, Debug)]
pub struct RealTime(Source);

#[derive(Clone, Debug)]
enum Source {
    /// The machine's: its time of day, and the real time passed since the
    /// source was made, by its monotonic clock.
    Machine { origin: Instant },
    /// One moved by hand.
    Manual(ManualTime),
}

/// What a source moved by hand calls each time it moves: a wait's ping.
pub(crate) type Moved = Arc<dyn Fn() + Send + Sync>;

impl RealTime {
    /// The machine's real time: its time of day, and its monotonic clock.
    pub fn machine() -> RealTime {
        RealTime(Source::Machine {
            origin: Instant::now(),
        })
    }

    /// The time of day.
    pub fn time_of_day(&self) -> SystemTime {
        match &self.0 {
            Source::Machine { .. } => SystemTime::now(),
            Source::Manual(manual) => manual.time_of_day(),
        }
    }

    /// The real time passed since the source was made: it never goes
    /// back, whatever is done to the time of day.
    pub fn elapsed(&self) -> Duration {
        match &self.0 {
            Source::Machine { origin } => origin.elapsed(),
            Source::Manual(manual) => manual.elapsed(),
        }
    }

    /// Calls `moved` each time this source is moved by hand, until what it
    /// returns is dropped: `None` for the machine's, which nobody moves.
    ///
    /// What a wait for a time on this source arms before it reads the time,
    /// so that a move after the reading wakes it.
    pub(crate) fn listen(&self, moved: Moved) -> Option<Listening> {
        match &self.0 {
            Source::Machine { .. } => None,
            Source::Manual(manual) => Some(manual.listen(moved)),
        }
    }

    /// Waits for what `heard` is told, or until `left` of this source's
    /// real time has passed, for good when `left` is `None`: `Ok(None)`
    /// when the time came first, and `Err` when every sender is gone.
    ///
    /// The machine's waits on its own clock. A source moved by hand waits
    /// for no real time of its own: with time left it waits until it is
    /// told, which the [`listen`](RealTime::listen)ing the caller armed
    /// does at each move, and with none it does not wait.
    pub(crate) fn hear<T>(
        &self,
        heard: &Receiver<T>,
        left: Option<Duration>,
    ) -> Result<Option<T>, Gone> {
        #[cfg(test)]
        if let Source::Manual(manual) = &self.0
            && let Some(waits) = &manual.lock().waits
        {
            let _ = waits.send(left);
        }
        match (&self.0, left) {
            (_, None) => heard.recv().map(Some).map_err(|_| Gone),
            (Source::Machine { .. }, Some(left)) => match heard.recv_timeout(left) {
                Ok(told) => Ok(Some(told)),
                Err(RecvTimeoutError::Timeout) => Ok(None),
                Err(RecvTimeoutError::Disconnected) => Err(Gone),
            },
            (Source::Manual(_), Some(left)) if left.is_zero() => match heard.try_recv() {
                Ok(told) => Ok(Some(told)),
                Err(TryRecvError::Empty) => Ok(None),
                Err(TryRecvError::Disconnected) => Err(Gone),
            },
            (Source::Manual(_), Some(_)) => heard.recv().map(Some).map_err(|_| Gone),
        }
    }
}

/// Every sender of a channel a wait hears on is gone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Gone;

impl Default for RealTime {
    /// The machine's.
    fn default() -> RealTime {
        RealTime::machine()
    }
}

impl From<ManualTime> for RealTime {
    fn from(manual: ManualTime) -> RealTime {
        RealTime(Source::Manual(manual))
    }
}

/// A source of real time a test moves by hand: made with a time of day to
/// start at, it never moves by itself, and [`move_on`](ManualTime::move_on)
/// moves both its readings on by the length it is given.
///
/// Given to a net's [`Clock`] (as a [`RealTime`], which it converts into),
/// it makes every real time the net reads a time the test sets: a test of a
/// real-time limit, of a recheck or of a pace moves the source past it and
/// sleeps for nothing. A wait for a time on it wakes when it is moved. A
/// clone is the same source.
#[derive(Clone)]
pub struct ManualTime(Arc<Mutex<Manual>>);

struct Manual {
    time_of_day: SystemTime,
    elapsed: Duration,
    /// What each wait armed on it calls at a move, by the number its
    /// [`Listening`] removes it by.
    listeners: Vec<(u64, Moved)>,
    next: u64,
    /// For the library's own tests: told, as a wait on it begins, how long
    /// that waits at most.
    #[cfg(test)]
    waits: Option<std::sync::mpsc::Sender<Option<Duration>>>,
}

impl ManualTime {
    /// A source standing at `time_of_day`, with no real time passed.
    pub fn new(time_of_day: SystemTime) -> ManualTime {
        ManualTime(Arc::new(Mutex::new(Manual {
            time_of_day,
            elapsed: Duration::ZERO,
            listeners: Vec::new(),
            next: 0,
            #[cfg(test)]
            waits: None,
        })))
    }

    /// Has each wait on this source from now on tell, as it begins, how much
    /// real time it waits at most, `None` for one that waits for no time: a
    /// test that hears so knows that a wait has begun, and for what, and
    /// needs no time of its own.
    #[cfg(test)]
    pub(crate) fn hear_waits(&self) -> Receiver<Option<Duration>> {
        let (told, waits) = std::sync::mpsc::channel();
        self.lock().waits = Some(told);
        waits
    }

    fn lock(&self) -> MutexGuard<'_, Manual> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Moves the time of day and the real time passed on by `length`, and
    /// wakes every wait for a time on this source, to read it again.
    ///
    /// # Panics
    ///
    /// If the time of day would go past what [`SystemTime`] can hold.
    pub fn move_on(&self, length: Duration) {
        let listeners: Vec<Moved> = {
            let mut manual = self.lock();
            manual.time_of_day = manual
                .time_of_day
                .checked_add(length)
                .expect("a manual time moved past what a time of day can hold");
            manual.elapsed = manual.elapsed.saturating_add(length);
            manual
                .listeners
                .iter()
                .map(|(_, moved)| Arc::clone(moved))
                .collect()
        };
        for moved in listeners {
            moved();
        }
    }

    /// The time of day.
    pub fn time_of_day(&self) -> SystemTime {
        self.lock().time_of_day
    }

    /// The real time passed since it was made: what it was moved on by.
    // Kept out of line, or the look at each firing's limits, which reads a
    // source of real time, can grow too large for the compiler to inline: a
    // firing beside 1,000 others reserved then costs about 5 % more.
    #[inline(never)]
    pub fn elapsed(&self) -> Duration {
        self.lock().elapsed
    }

    fn listen(&self, moved: Moved) -> Listening {
        let mut manual = self.lock();
        let id = manual.next;
        manual.next += 1;
        manual.listeners.push((id, moved));
        Listening {
            manual: self.clone(),
            id,
        }
    }
}

impl std::fmt::Debug for ManualTime {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let manual = self.lock();
        f.debug_struct("ManualTime")
            .field("time_of_day", &manual.time_of_day)
            .field("elapsed", &manual.elapsed)
            .field("listeners", &manual.listeners.len())
            .finish()
    }
}

/// A wait armed on a [`ManualTime`]: what it calls at each move, until this
/// is dropped.
pub(crate) struct Listening {
    manual: ManualTime,
    id: u64,
}

impl Drop for Listening {
    fn drop(&mut self) {
        self.manual
            .lock()
            .listeners
            .retain(|(id, _)| *id != self.id);
    }
}

// ----- the clock a net is given ---------------------------------------------

/// The clock a tree of nets goes by: a setting, handed to the builder of
/// the outermost net ([`NetBuilder::clock`](crate::NetBuilder::clock)),
/// from which the net makes its clock as it is built. Two nets built from
/// one setting have two clocks.
///
/// - [`Clock::real`], the default, follows the time of day of its source.
/// - [`Clock::simulated`] starts at the instant given and runs at its
///   [rate](Clock::rate), 0 unless given: at 0 it stands still and moves
///   only by [`advance`](Net::advance) and by a run until an instant
///   ([`Limits::until`](crate::drivers::Limits::until)); at 1 it runs at the speed of real
///   time, at 60 an hour a minute.
///
/// Either may be given its [source](Clock::source) of real time, the
/// machine's unless it is.
///
/// ```
/// use std::time::{Duration, SystemTime};
/// use petritype::{Clock, NetBuilder};
///
/// let nine = SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000);
/// let mut b = NetBuilder::new();
/// b.clock(Clock::simulated(nine));
/// let mut net = b.build()?;
/// assert_eq!(net.now(), nine);
/// assert_eq!(net.advance_by(Duration::from_secs(90))?, nine + Duration::from_secs(90));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone, Debug, Default)]
pub struct Clock {
    start: Option<SystemTime>,
    rate: Option<f64>,
    source: Option<RealTime>,
}

impl Clock {
    /// The real clock: it follows the time of day of its source.
    pub fn real() -> Clock {
        Clock::default()
    }

    /// A simulated clock that starts at `start`, at rate 0 unless given
    /// one ([`rate`](Clock::rate)). A start before 1970-01-01T00:00:00Z,
    /// or after 9999-12-31T23:59:59.999Z, the last instant a clock keeps,
    /// is refused where the clock is made: by
    /// [`build`](crate::NetBuilder::build) with
    /// [`BuildError::InvalidClockStart`](crate::BuildError::InvalidClockStart),
    /// and by [`set_clock`](Net::set_clock) with
    /// [`NetError::InvalidClockStart`].
    pub fn simulated(start: SystemTime) -> Clock {
        Clock {
            start: Some(start),
            ..Clock::default()
        }
    }

    /// The rate of a simulated clock: how fast it runs against real time,
    /// a finite number, 0 or more. Any other, or a rate given the real
    /// clock, is refused where the clock is made: by
    /// [`build`](crate::NetBuilder::build) with
    /// [`BuildError::InvalidClockRate`](crate::BuildError::InvalidClockRate),
    /// and by [`set_clock`](Net::set_clock) with
    /// [`NetError::InvalidClockRate`].
    #[must_use]
    pub fn rate(mut self, rate: f64) -> Clock {
        self.rate = Some(rate);
        self
    }

    /// The source of real time the clock reads, in place of the machine's.
    #[must_use]
    pub fn source(mut self, source: impl Into<RealTime>) -> Clock {
        self.source = Some(source.into());
        self
    }

    /// The rate refused, if the setting has one: one that is not a finite
    /// number 0 or more, or any given the real clock.
    pub(crate) fn refused_rate(&self) -> Option<f64> {
        match (self.start, self.rate) {
            (None, Some(rate)) => Some(rate),
            (Some(_), Some(rate)) if !valid_rate(rate) => Some(rate),
            _ => None,
        }
    }

    /// The start refused, if the setting has one: before 1970-01-01, or
    /// after the [last instant](last_instant) a clock keeps.
    pub(crate) fn refused_start(&self) -> Option<SystemTime> {
        self.start
            .filter(|start| *start < SystemTime::UNIX_EPOCH || *start > last_instant())
    }

    /// The clock made from this setting, reading `source` unless the
    /// setting names one. The setting is a valid one.
    fn made(&self, source: RealTime) -> Reading {
        let source = self.source.clone().unwrap_or(source);
        let kind = match self.start {
            None => Kind::Real,
            Some(start) => {
                // `+ 0.0` makes a rate of -0 a rate of 0.
                let rate = self.rate.map_or(0.0, |rate| rate + 0.0);
                Kind::Simulated {
                    rate,
                    pace: Fraction::of_rate(rate),
                    at: nanoseconds_to(start),
                    since: source.elapsed(),
                }
            }
        };
        Reading {
            source,
            kind,
            told: None,
        }
    }
}

/// How far a run until an instant
/// ([`Limits::until`](crate::drivers::Limits::until)) that is asked of a net
/// inside another may move the clock of the outermost net, where that stands
/// still: a setting of the outermost net
/// ([`NetBuilder::horizon_for_runs_inside`](crate::NetBuilder::horizon_for_runs_inside),
/// [`Net::set_horizon_for_runs_inside`]). Such a run ends once the clock reads
/// the horizon and it has done what is due then. The horizon never lets a run
/// pass the instant it was given, nor moves the clock back.
///
/// It limits no [`advance`](Net::advance) and no run of the outermost net, and
/// does not count on a clock that moves.
///
/// ```
/// use std::time::{Duration, SystemTime};
/// use petritype::drivers::{self, Limits, Mode};
/// use petritype::{Clock, HorizonForRunsInside, NetBuilder, Timing};
///
/// let nine = SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000);
/// let minutes = |n: u64| Duration::from_secs(60 * n);
/// let mut engine = NetBuilder::new();
/// engine
///     .transition("Tick", (), (), || ())
///     .inline()
///     .timing(Timing::every(minutes(4)));
/// let mut car = NetBuilder::new();
/// car.clock(Clock::simulated(nine));
/// car.horizon_for_runs_inside(HorizonForRunsInside::UpTo(nine + minutes(5)));
/// let engine = car.subnet_place("Engine", engine.build()?);
/// let mut car = car.build()?;
///
/// let until = Limits { until: Some(nine + minutes(10)), ..Limits::default() };
/// let ticked = car.subnet_scope(engine.id(), |engine| {
///     drivers::run(engine, Mode::Sequential, until).map(|summary| summary.counts.landed)
/// })??;
/// assert_eq!((ticked, car.now()), (1, nine + minutes(5)));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum HorizonForRunsInside {
    /// To any instant: what a net has unless it says otherwise.
    #[default]
    ToAnyInstant,
    /// Up to this instant, taken down to a whole millisecond. One at or before
    /// the clock's reading lets a run move nothing, as [`NotAtAll`](HorizonForRunsInside::NotAtAll) does.
    UpTo(SystemTime),
    /// Not at all: such a run does what is due at the clock's reading and
    /// ends.
    NotAtAll,
}

impl HorizonForRunsInside {
    /// The instant a run until `until` may move a clock that reads `now` to at
    /// the latest; `None` where it may not move it.
    pub(crate) fn as_far_as(self, until: SystemTime, now: SystemTime) -> Option<SystemTime> {
        let far = match self {
            HorizonForRunsInside::ToAnyInstant => until,
            HorizonForRunsInside::UpTo(horizon) => whole_milliseconds_down(horizon).min(until),
            HorizonForRunsInside::NotAtAll => return None,
        };
        (far > now).then_some(far)
    }

    /// Whether a run until `until` that ends as a clock that stands still reads
    /// `now` has reached this horizon: it keeps the run from moving the clock to
    /// its instant, or the clock reads the very instant of it.
    pub(crate) fn is_reached(self, until: SystemTime, now: SystemTime) -> bool {
        match self {
            HorizonForRunsInside::ToAnyInstant => false,
            HorizonForRunsInside::UpTo(horizon) => {
                let horizon = whole_milliseconds_down(horizon);
                horizon == now || now < until && horizon < now
            }
            HorizonForRunsInside::NotAtAll => now < until,
        }
    }
}

/// Whether `rate` is one a simulated clock may run at.
fn valid_rate(rate: f64) -> bool {
    rate.is_finite() && rate >= 0.0
}

// ----- a net's clock ---------------------------------------------------------

/// What a net keeps of its clock: the clock of its tree, which every net in
/// the tree shares, and whether this net is the tree's outermost. Behind a
/// lock, so that a net that enters a tree, wherever it is, takes the
/// tree's clock through a shared borrow.
/// With it, where the net stands in the walk down that tree
/// ([`Stands`]), set each time a call goes down into it.
pub(crate) struct NetClock(Mutex<Link>, Mutex<Stood>);

/// Where a net stands, with one copy to share, made once something asks for it
/// and dropped as the net stands elsewhere.
#[derive(Default)]
struct Stood {
    at: Stands,
    shared: Option<Arc<Stands>>,
}

#[derive(Clone)]
struct Link {
    shared: Arc<SharedClock>,
    outermost: bool,
    /// How far a run of a net inside may move the clock, by an outermost net:
    /// the net's and not its clock's, so kept as the clock is made again. A
    /// net inside another has the default, set as it enters, and has it still
    /// as it leaves.
    horizon: HorizonForRunsInside,
}

/// The clock of a tree of nets, shared by every net in it; the spawner
/// its outermost net was given, which serves every net in the tree as its
/// clock does ([`Net::set_spawner`](crate::Net::set_spawner)); what that
/// net calls as a transition function of the tree returns; the thread
/// limit in force in the tree ([`Net::threads`](crate::Net::threads)), the
/// calls on threads counted against it
/// ([`Net::threads_in_use`](crate::Net::threads_in_use)), and whether the
/// system refused a thread in the tree
/// ([`Net::thread_refused`](crate::Net::thread_refused)). A net that leaves
/// the tree, or one built, restored or duplicated, has a clock of its own,
/// and so no spawner until given one, a thread limit of 16 until a call
/// states another, only the calls it counts itself, and no thread refused.
pub(crate) struct SharedClock {
    reading: Mutex<Reading>,
    spawner: Mutex<Option<crate::firing::Spawner>>,
    /// What its outermost net was given to call as a transition function
    /// returns ([`Net::wake_on_return`](crate::Net::wake_on_return)): each
    /// function asks for it here as it returns, whichever net of the tree
    /// launched it, so one given or taken off meanwhile counts for it. That
    /// net keeps it, and so it lapses here as the net replaces it, takes it
    /// off or is dropped.
    wake: Mutex<Option<crate::firing::WakeLent>>,
    /// The number of threads the last call in the tree that stated one
    /// stated, 16 before any.
    threads: AtomicUsize,
    /// The calls on threads counted in the tree, its threads in use, by
    /// their `per_thread`, none at 0: one for each
    /// [`Counted`](crate::thread_limit::Counted) of a net of the tree.
    in_use: Mutex<InUse>,
    /// Whose each of those calls is, by the number it was counted in as.
    calls: Mutex<std::collections::BTreeMap<u64, Call>>,
    /// Whether the system refused a thread to a launch in the tree while a
    /// call on a thread counted there, and no call's share has been given
    /// back in the tree since.
    thread_refused: AtomicBool,
    /// How many firings of the tree whose cancel was asked have not ended,
    /// one for each [`CancelAsked`]: while there is none, no call looks for
    /// one a cancel left among the reservations of the nets inside. A net
    /// where one waits is busy, and so leaves the tree by no call and enters
    /// no other.
    cancels_asked: AtomicUsize,
    /// How many cancels have been asked in the tree: what is due, a next try
    /// among it, is worked out again after each, since one is asked under a
    /// function that still reads the net, which marks nothing there.
    asks: AtomicU64,
    /// The piece of work under way in the tree, or the last one: what an
    /// answer read from outside a net holds for ([`Work`]).
    work: AtomicU64,
    /// The piece of work since which answers hold, while an earlier one is
    /// gone on with ([`Work::resume`]); `u64::MAX`, none, otherwise.
    since: AtomicU64,
    /// The number of the first piece of work after the clock last moved:
    /// no answer of one before it holds.
    moved: AtomicU64,
    /// How many calls into the tree are within the piece of work under
    /// way; none between pieces.
    open: AtomicUsize,
    /// The instant a run of a net of the tree goes until, while it goes and
    /// the clock moves.
    run: Mutex<Option<RunInstant>>,
    /// Counts up as each transition function of the tree returns, and again
    /// as its thread or task is done with its firing: what a landing judges
    /// by which had as it began ([`LandingBegan`]).
    returns: AtomicU64,
    /// The scopes open in the tree, for a run until an instant of a net one
    /// lends.
    pub(crate) scopes: crate::runs_inside::OpenScopes,
}

/// The moment a landing began, by which it judges, in every net of its tree,
/// which transition functions have returned (`firing.md` 2): the count of
/// returns as it stood. Each function keeps the number it returned as
/// ([`returned`](SharedClock::returned)), taken under the lock that marks it
/// returned, so that a landing that finds it returned finds its number, and
/// a higher one than this says that it returned while the landing went on.
/// A number and no walk: it costs a net with nothing in flight one read.
pub(crate) struct LandingBegan {
    clock: Arc<SharedClock>,
    returns: u64,
}

impl LandingBegan {
    /// Whether a function that returned as the `number`th on `clock` had as
    /// the landing began. One on another clock always had: its net left the
    /// tree it was launched in, which one with a firing in flight never does,
    /// so that it is a function the engine abandoned there.
    pub(crate) fn after(&self, clock: &Arc<SharedClock>, number: NonZeroU64) -> bool {
        number.get() <= self.returns || !Arc::ptr_eq(clock, &self.clock)
    }

    /// The clock of the tree the landing is in.
    pub(crate) fn clock(&self) -> &SharedClock {
        &self.clock
    }
}

/// The instant a run goes until on a clock that moves, and where the run
/// stands against it (`time.md` 21).
#[derive(Clone, Copy, Debug)]
struct RunInstant {
    until: SystemTime,
    /// The launch phase of the run's last round, which began once the clock
    /// read the instant, is under way: it launches what was due by the
    /// instant, though the clock reads later.
    last: bool,
    /// The instant passed while a firing held the run, which waited for its
    /// function, or while one was in flight that has returned since: the run
    /// launches nothing more.
    over: bool,
    /// A try due by the clock's reading was looked for and held back.
    held_back: bool,
}

/// A run's instant, kept on its tree's clock until this is dropped.
#[must_use = "a run's instant is kept while this is held"]
pub(crate) struct RunUntil(Arc<SharedClock>);

impl RunUntil {
    /// Whether the instant passed while a firing held the run, and whether
    /// a try due by the clock's reading was held back for it.
    pub(crate) fn past(&self) -> (bool, bool) {
        self.0
            .run()
            .as_ref()
            .map_or((false, false), |run| (run.over, run.held_back))
    }
}

impl Drop for RunUntil {
    fn drop(&mut self) {
        self.0.end_run_instant();
    }
}

impl SharedClock {
    /// A landing in this clock's tree begins now.
    pub(crate) fn landing_begins(self: &Arc<Self>) -> LandingBegan {
        LandingBegan {
            clock: Arc::clone(self),
            returns: self.returns.load(Ordering::SeqCst),
        }
    }

    /// A transition function of the tree returns now, or its thread or task
    /// is done with its firing: the number it does so as, the first 1.
    pub(crate) fn returned(&self) -> NonZeroU64 {
        let before = self.returns.fetch_add(1, Ordering::SeqCst);
        NonZeroU64::MIN.saturating_add(before)
    }

    fn run(&self) -> MutexGuard<'_, Option<RunInstant>> {
        self.run.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Keeps `until`, the instant a run of a net of this tree goes until:
    /// on a clock that moves, what is due is judged by it from now, and
    /// nothing the run launches launches once it has passed. On one that
    /// stands still, which passes it only as the run moves it, nothing is
    /// kept.
    pub(crate) fn run_until(self: &Arc<Self>, until: SystemTime) -> RunUntil {
        if self.rate() != Some(0.0) {
            *self.run() = Some(RunInstant {
                until,
                last: false,
                over: false,
                held_back: false,
            });
        }
        RunUntil(Arc::clone(self))
    }

    /// The run launches nothing more, and what is due is judged by the
    /// clock's reading again, as its end reads it.
    pub(crate) fn end_run_instant(&self) {
        *self.run() = None;
    }

    /// The launch phase of the run's last round begins, or is over.
    pub(crate) fn last_launches(&self, last: bool) {
        if let Some(run) = self.run().as_mut() {
            run.last = last;
        }
    }

    /// A firing has held the run, which waited for its function: where the
    /// instant has passed meanwhile the run is over, but in its last round,
    /// which is so already.
    pub(crate) fn held_the_run(&self) {
        if self.run().is_none() {
            return;
        }
        let now = self.now();
        if let Some(run) = self.run().as_mut() {
            run.over |= !run.last && now > run.until;
        }
    }

    /// The firing `watch` watches is about to land, its function returned:
    /// where the run's instant had passed by then, the firing was in flight
    /// as it passed, and the run is over, what its landing lets launch
    /// included. Not so an `inline` one that lands in the launch phase of the
    /// run's last round, which began past the instant and launched it.
    pub(crate) fn landing(&self, watch: &crate::firing::FunctionWatch, inline: bool) {
        if let Some(run) = self.run().as_mut() {
            run.over |= !(inline && run.last) && watch.returned_past(run.until);
        }
    }

    /// Whether the run's instant passed while a firing held it, or before
    /// one in flight as it passed returned and landed.
    pub(crate) fn run_is_over(&self) -> bool {
        self.run().as_ref().is_some_and(|run| run.over)
    }

    /// Whether a run given an instant may launch now, as asked before each
    /// of its launches: until that has passed, and in the launch phase of
    /// its last round. Always, where no run was given one.
    pub(crate) fn run_launches(&self) -> bool {
        let Some(run) = *self.run() else {
            return true;
        };
        !run.over && (run.last || self.now() <= run.until)
    }

    /// The instant a run that goes was given, on a clock that moves.
    pub(crate) fn run_goes_until(&self) -> Option<SystemTime> {
        self.run().as_ref().map(|run| run.until)
    }

    /// The instant what is due is judged by, the clock reading `now`: that,
    /// and no later than the instant of a run given one, so that what came
    /// due after it does not launch, nor holds anything back.
    pub(crate) fn due_by(&self, now: SystemTime) -> SystemTime {
        self.run().as_ref().map_or(now, |run| now.min(run.until))
    }

    /// Notes that a try due by the clock's reading was held back for the
    /// run's instant.
    pub(crate) fn held_a_try_back(&self) {
        if let Some(run) = self.run().as_mut() {
            run.held_back = true;
        }
    }
}

/// One piece of work in a tree of nets, held while it lasts: a call that
/// reads or changes a net begins one where none is under way, and joins the
/// one under way where one is, so that one call, and every call it makes,
/// is one piece of work. What a function that reads external state
/// answered holds for the piece of work it was asked in alone. A move of
/// the tree's clock is a change that reaches what reads external state: it
/// is asked again after it, within the call that moved the clock too.
/// Only the call that began a piece of work holds it: one that joins it
/// ends within it, so holds nothing.
#[must_use = "a piece of work lasts while it is held"]
pub(crate) struct Work(Option<Arc<SharedClock>>);

impl Work {
    /// Begins a piece of work in the tree this net's clock is in, or joins
    /// the one under way; with whether it began one.
    pub(crate) fn begin(clock: &NetClock) -> (Work, bool) {
        let link = clock.0.lock().unwrap_or_else(PoisonError::into_inner);
        let shared = &link.shared;
        if shared.open.load(Ordering::SeqCst) > 0 {
            return (Work(None), false);
        }
        shared.open.fetch_add(1, Ordering::SeqCst);
        shared.work.fetch_add(1, Ordering::SeqCst);
        (Work(Some(Arc::clone(shared))), true)
    }

    /// Goes on with the piece of work numbered `since` in the tree this
    /// net's clock is in, or joins the one under way: what was answered in
    /// it, and in any after it, holds, but for a move of the clock since,
    /// after which what reads external state is asked again.
    pub(crate) fn resume(clock: &NetClock, since: u64) -> Work {
        let link = clock.0.lock().unwrap_or_else(PoisonError::into_inner);
        let shared = &link.shared;
        if shared.open.load(Ordering::SeqCst) > 0 {
            return Work(None);
        }
        shared.open.fetch_add(1, Ordering::SeqCst);
        let since = since.max(shared.moved.load(Ordering::SeqCst));
        shared.since.store(since, Ordering::SeqCst);
        Work(Some(Arc::clone(shared)))
    }
}

impl SharedClock {
    /// What a move of the clock does beside: what reads external state
    /// answered before it no longer holds ([`Work`]).
    fn moved(&self) {
        let work = self.work.fetch_add(1, Ordering::SeqCst) + 1;
        self.moved.store(work, Ordering::SeqCst);
        self.since.store(u64::MAX, Ordering::SeqCst);
    }

    /// The pieces of work whose answers hold now: the one under way, or the
    /// last one, and, where an earlier one is gone on with, those since it.
    fn works(&self) -> RangeInclusive<u64> {
        let work = self.work.load(Ordering::SeqCst);
        self.since.load(Ordering::SeqCst).min(work)..=work
    }
}

impl std::fmt::Debug for Work {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Work")
            .field(
                &self
                    .0
                    .as_ref()
                    .map(|shared| shared.work.load(Ordering::SeqCst)),
            )
            .finish()
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        if let Some(shared) = &self.0 {
            shared.since.store(u64::MAX, Ordering::SeqCst);
            shared.open.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

/// A clock's state: its source, its kind, and the last reading it told,
/// which the next never goes below.
#[derive(Clone, Debug)]
struct Reading {
    source: RealTime,
    kind: Kind,
    told: Option<SystemTime>,
}

#[derive(Clone, Debug)]
enum Kind {
    Real,
    /// At `rate`, the number `pace`, reading `at`, in nanoseconds since 1970
    /// and exactly, when its source had passed `since`.
    Simulated {
        rate: f64,
        pace: Fraction,
        at: Fraction,
        since: Duration,
    },
}

impl NetClock {
    /// The clock of an outermost net, made from `setting`, a valid one, and
    /// how far a run of a net inside may move it.
    pub(crate) fn new(setting: &Clock, horizon: HorizonForRunsInside) -> NetClock {
        let link = Link {
            shared: Arc::new(SharedClock::of(setting.made(RealTime::machine()))),
            outermost: true,
            horizon,
        };
        NetClock(Mutex::new(link), Mutex::default())
    }

    fn link(&self) -> Link {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// The clock of the tree this net is in.
    pub(crate) fn shared(&self) -> Arc<SharedClock> {
        self.link().shared
    }

    /// The piece of work under way in the tree this net is in, `None`
    /// where none is ([`Work`]).
    pub(crate) fn work_under_way(&self) -> Option<u64> {
        self.works_under_way().map(|works| *works.end())
    }

    /// The pieces of work whose answers and failures hold in the one under
    /// way in the tree this net is in: it alone, or, where it goes on with
    /// an earlier one ([`Work::resume`]), those since that one. `None` where
    /// none is under way.
    pub(crate) fn works_under_way(&self) -> Option<RangeInclusive<u64>> {
        let link = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        (link.shared.open.load(Ordering::SeqCst) > 0).then(|| link.shared.works())
    }

    /// Whether what was answered in the piece of work `work` holds now.
    pub(crate) fn holds(&self, work: u64) -> bool {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .shared
            .works()
            .contains(&work)
    }

    /// The piece of work under way in the tree this net is in, or the
    /// last one ([`Work`]).
    pub(crate) fn work(&self) -> u64 {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .shared
            .work
            .load(Ordering::SeqCst)
    }

    /// Whether this net is the outermost of its tree, whose clock it moves.
    pub(crate) fn is_outermost(&self) -> bool {
        self.link().outermost
    }

    /// How far a run of a net inside may move the clock, as this net, an
    /// outermost one, says: `None` where the clock moves by itself, and of a net
    /// inside.
    pub(crate) fn horizon_if_it_stands(&mut self) -> Option<HorizonForRunsInside> {
        let link = self.0.get_mut().unwrap_or_else(PoisonError::into_inner);
        (link.outermost && link.shared.rate() == Some(0.0)).then_some(link.horizon)
    }

    /// The clock of the tree this net is in, for one that holds the net alone.
    pub(crate) fn shared_mut(&mut self) -> &SharedClock {
        &self
            .0
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner)
            .shared
    }

    /// How far a run of a net inside may move the clock, as this net, an
    /// outermost one, says; `None` of a net inside.
    pub(crate) fn horizon(&self) -> Option<HorizonForRunsInside> {
        let link = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        link.outermost.then_some(link.horizon)
    }

    /// Sets it.
    fn set_horizon(&self, horizon: HorizonForRunsInside) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .horizon = horizon;
    }

    /// Whether this net is inside another.
    pub(crate) fn is_inside(&self) -> bool {
        let link = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        !link.outermost
    }

    /// Goes by `shared`, as a net inside a tree: true if that is another
    /// clock than the one it went by.
    fn enter(&self, shared: &Arc<SharedClock>) -> bool {
        let mut link = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if Arc::ptr_eq(&link.shared, shared) {
            return false;
        }
        link.shared = Arc::clone(shared);
        link.outermost = false;
        link.horizon = HorizonForRunsInside::default();
        true
    }

    /// Leaves the tree this net is in, the outermost net of a tree of its
    /// own, which goes by a copy of the clock it went by, the same kind,
    /// reading, rate and source, and lets a run of a net inside move it to any
    /// instant: the copy, for the nets inside it.
    fn leave(&self) -> Arc<SharedClock> {
        let mut link = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let copy = Arc::new(SharedClock::of(link.shared.lock().clone()));
        link.shared = Arc::clone(&copy);
        link.outermost = true;
        *self.stand() = Stood::default();
        copy
    }

    /// Where this net stands in the walk down its tree.
    pub(crate) fn stands(&self) -> Stands {
        self.stand().at.clone()
    }

    /// The same, in a copy that is shared while the net stands there.
    pub(crate) fn stands_shared(&self) -> Arc<Stands> {
        let mut stood = self.stand();
        let Stood { at, shared } = &mut *stood;
        Arc::clone(shared.get_or_insert_with(|| Arc::new(at.clone())))
    }

    /// The same, of an outermost net, wherever it stood before, nowhere.
    pub(crate) fn stands_now(&self) -> Stands {
        match self.is_outermost() {
            true => Stands::new(),
            false => self.stands(),
        }
    }

    fn stand(&self) -> MutexGuard<'_, Stood> {
        self.1.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Notes that this net stands at `step` in the net that stands at
    /// `around`, as a call goes down into it.
    pub(crate) fn stands_in(&self, around: &Stands, step: Stand) {
        self.stand_at(around, step);
    }

    /// The same, `around` being the clock of the net around.
    pub(crate) fn stands_under(&self, around: &NetClock, step: Stand) {
        self.stand_at(&around.stand().at, step);
    }

    fn stand_at(&self, around: &[Stand], step: Stand) {
        let mut stood = self.stand();
        // Most calls go down where the last one did.
        if let Some((last, above)) = stood.at.split_last()
            && last.is_same(&step)
            && above.len() == around.len()
            && above
                .iter()
                .zip(around)
                .all(|(one, other)| one.is_same(other))
        {
            return;
        }
        stood.shared = None;
        stood.at.clear();
        stood.at.extend_from_slice(around);
        stood.at.push(step);
    }

    /// Goes by `copy`, the clock the net around it took as it left its
    /// tree, inside it still.
    fn follow(&self, copy: &Arc<SharedClock>) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).shared = Arc::clone(copy);
    }

    /// Makes the clock of this net's tree a copy of the one `original`
    /// goes by, the same kind, reading, rate and source: what a copy of a
    /// net goes by, a clock of its own. With it the horizon that net has, where
    /// it is an outermost one.
    #[cfg(feature = "serde")]
    pub(crate) fn take_copy_of(&self, original: &NetClock) {
        let reading = original.shared().lock().clone();
        *self.shared().lock() = reading;
        self.set_horizon(original.horizon().unwrap_or_default());
    }

    /// The reading the clock tells.
    pub(crate) fn now(&self) -> SystemTime {
        self.shared().now()
    }

    /// The source of real time the clock reads.
    pub(crate) fn real_time(&self) -> RealTime {
        self.shared().lock().source.clone()
    }
}

impl std::fmt::Debug for NetClock {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let link = self.link();
        f.debug_struct("NetClock")
            .field("reading", &*link.shared.lock())
            .field("outermost", &link.outermost)
            .finish()
    }
}

/// A firing whose cancel was asked
/// ([`Flight::ask_cancel`](crate::transition::Flight::ask_cancel)), counted on
/// the clock of its tree until the net lets go of the firing, however it ends.
pub(crate) struct CancelAsked(Arc<SharedClock>);

impl CancelAsked {
    pub(crate) fn of(clock: &Arc<SharedClock>) -> CancelAsked {
        clock.cancels_asked.fetch_add(1, Ordering::Relaxed);
        clock.asks.fetch_add(1, Ordering::SeqCst);
        CancelAsked(Arc::clone(clock))
    }
}

impl Drop for CancelAsked {
    fn drop(&mut self) {
        self.0.cancels_asked.fetch_sub(1, Ordering::Relaxed);
    }
}

impl SharedClock {
    /// The clock of a tree on the machine's real time, for a unit test.
    #[cfg(test)]
    pub(crate) fn for_test() -> SharedClock {
        SharedClock::of(Clock::real().made(RealTime::machine()))
    }

    /// The clock of a tree that reads `reading`, with no spawner, no
    /// thread limit stated and no call counted.
    fn of(reading: Reading) -> SharedClock {
        SharedClock {
            reading: Mutex::new(reading),
            spawner: Mutex::new(None),
            wake: Mutex::new(None),
            threads: AtomicUsize::new(crate::thread_limit::ThreadLimit::DEFAULT.get()),
            in_use: Mutex::new(InUse::new()),
            calls: Mutex::default(),
            work: AtomicU64::new(0),
            since: AtomicU64::new(u64::MAX),
            moved: AtomicU64::new(0),
            open: AtomicUsize::new(0),
            thread_refused: AtomicBool::new(false),
            cancels_asked: AtomicUsize::new(0),
            asks: AtomicU64::new(0),
            run: Mutex::new(None),
            returns: AtomicU64::new(0),
            scopes: Default::default(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Reading> {
        self.reading.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The spawner of the tree, if its outermost net was given one.
    pub(crate) fn spawner(&self) -> Option<crate::firing::Spawner> {
        self.spawner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Gives the tree `spawner`, or takes its spawner off.
    pub(crate) fn set_spawner(&self, spawner: Option<crate::firing::Spawner>) {
        *self.spawner.lock().unwrap_or_else(PoisonError::into_inner) = spawner;
    }

    /// What the return of a transition function of the tree calls, if its
    /// outermost net was given anything.
    pub(crate) fn wake(&self) -> Option<crate::firing::Wake> {
        self.wake
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .and_then(crate::firing::WakeLent::upgrade)
            .map(|wake| crate::firing::Wake::clone(&wake))
    }

    /// Has the return of each transition function of the tree call `wake`,
    /// what its outermost net was given, or nothing.
    pub(crate) fn set_wake(&self, wake: Option<&Arc<crate::firing::Wake>>) {
        *self.wake.lock().unwrap_or_else(PoisonError::into_inner) = wake.map(Arc::downgrade);
    }

    /// The thread limit in force in the tree.
    pub(crate) fn threads(&self) -> NonZeroUsize {
        NonZeroUsize::new(self.threads.load(Ordering::Relaxed))
            .expect("only a whole number of 1 or more is kept")
    }

    /// Makes `threads` the thread limit in force in the tree.
    pub(crate) fn set_threads(&self, threads: NonZeroUsize) {
        self.threads.store(threads.get(), Ordering::Relaxed);
    }

    /// The calls on threads counted in the tree, by their `per_thread`.
    pub(crate) fn in_use(&self) -> InUse {
        self.in_use
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Counts `call` in: its number here, the next after those counted.
    pub(crate) fn count_in(&self, call: Call) -> u64 {
        *self
            .in_use
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(call.per_thread)
            .or_default() += 1;
        let mut calls = self.calls.lock().unwrap_or_else(PoisonError::into_inner);
        let number = calls.last_key_value().map_or(0, |(last, _)| last + 1);
        calls.insert(number, call);
        number
    }

    /// Counts the call numbered `number` out, one counted in before.
    pub(crate) fn count_out(&self, number: u64) -> Option<Call> {
        let call = self
            .calls
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&number);
        debug_assert!(
            call.is_some(),
            "a call counted out, {number}, was counted in"
        );
        let call = call?;
        let mut in_use = self.in_use.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(count) = in_use.get_mut(&call.per_thread) {
            *count -= 1;
            if *count == 0 {
                in_use.remove(&call.per_thread);
            }
        }
        Some(call)
    }

    /// Notes that the cancel of the firing whose call is numbered `number` was
    /// asked.
    pub(crate) fn ask_cancel_of(&self, number: u64) {
        let mut calls = self.calls.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(call) = calls.get_mut(&number) {
            call.cancel_asked = true;
        }
    }

    /// Notes that the net of the call numbered `number` stands at `stands`.
    pub(crate) fn stand_call(&self, number: u64, stands: &Stands) {
        let mut calls = self.calls.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(call) = calls.get_mut(&number) {
            call.stands.clone_from(stands);
        }
    }

    /// The first of the calls counted now, in the order the tree is walked,
    /// a net before the nets inside it, each net's by firing id: `None`
    /// where there is none, or where one is of a function the
    /// engine abandoned, which no launch of the tree waits a thread for.
    pub(crate) fn first_call(&self) -> Option<Call> {
        let calls = self.calls.lock().unwrap_or_else(PoisonError::into_inner);
        if calls.values().any(|call| call.abandoned) {
            return None;
        }
        calls
            .values()
            .min_by(|one, other| (&one.stands, one.firing.0).cmp(&(&other.stands, other.firing.0)))
            .cloned()
    }

    /// Whether the system refused a thread in the tree, and no call's
    /// share has been given back there since.
    pub(crate) fn thread_refused(&self) -> bool {
        self.thread_refused.load(Ordering::Relaxed)
    }

    /// Keeps that the system refused a thread in the tree, `refused`, or
    /// that a call's share was given back there, which lifts a refusal.
    pub(crate) fn set_thread_refused(&self, refused: bool) {
        self.thread_refused.store(refused, Ordering::Relaxed);
    }

    /// Whether a firing of the tree whose cancel was asked has not ended.
    pub(crate) fn cancel_asked(&self) -> bool {
        self.cancels_asked.load(Ordering::Relaxed) > 0
    }

    /// How many cancels have been asked in the tree.
    pub(crate) fn asks(&self) -> u64 {
        self.asks.load(Ordering::SeqCst)
    }

    /// The reading the clock tells: a whole millisecond, the exact one
    /// taken down, and never below one told before.
    pub(crate) fn now(&self) -> SystemTime {
        self.lock().read()
    }

    /// The real time until the clock reads `at`, by its source: zero once
    /// it does, and `None` on a clock that stands still before it, which
    /// no real time brings there.
    pub(crate) fn real_time_until(&self, at: SystemTime) -> Option<Duration> {
        let mut reading = self.lock();
        if reading.read() >= at {
            return Some(Duration::ZERO);
        }
        match &reading.kind {
            Kind::Real => Some(at.duration_since(reading.of_the_day()).unwrap_or_default()),
            Kind::Simulated { rate: 0.0, .. } => None,
            // Rounded up, so as never to wake early.
            Kind::Simulated { pace, .. } => {
                let ahead = nanoseconds_to(at).less(&reading.exact());
                Some(ahead.over(pace).up().map_or(Duration::MAX, nanoseconds))
            }
        }
    }

    /// Moves the clock, a simulated one, on to `to`, unless it reads later:
    /// its reading then.
    pub(crate) fn go_on_to(&self, to: SystemTime) -> SystemTime {
        let mut reading = self.lock();
        let exact = reading.exact();
        reading.go_on_from(&exact.max(nanoseconds_to(to)));
        self.moved();
        reading.read()
    }

    /// Whether the clock has come to `at`, a simulated one by its exact
    /// reading, which is told taken down to the millisecond.
    pub(crate) fn has_come_to(&self, at: SystemTime) -> bool {
        let mut reading = self.lock();
        match reading.kind {
            Kind::Real => reading.read() >= at,
            Kind::Simulated { .. } => reading.exact() >= nanoseconds_to(at),
        }
    }

    /// The rate of a simulated clock; `None` for the real clock.
    pub(crate) fn rate(&self) -> Option<f64> {
        match self.lock().kind {
            Kind::Real => None,
            Kind::Simulated { rate, .. } => Some(rate),
        }
    }

    /// The source of real time the clock reads.
    pub(crate) fn real_time(&self) -> RealTime {
        self.lock().source.clone()
    }
}

impl Reading {
    /// The reading, told.
    fn read(&mut self) -> SystemTime {
        let exact = match self.kind {
            Kind::Real => self.of_the_day(),
            Kind::Simulated { .. } => instant_at(self.exact().down()).unwrap_or_else(last_instant),
        };
        self.tell(exact)
    }

    /// The time of day the source reads: a clock holds at the
    /// [last instant](last_instant) it keeps.
    fn of_the_day(&self) -> SystemTime {
        self.source.time_of_day().min(last_instant())
    }

    /// The exact reading of a simulated clock, the one moved, before it is
    /// taken down to the millisecond, in nanoseconds since 1970: it holds at
    /// the [last instant](last_instant) a clock keeps.
    fn exact(&self) -> Fraction {
        let Kind::Simulated {
            rate,
            pace,
            at,
            since,
        } = &self.kind
        else {
            unreachable!("only a simulated clock is moved")
        };
        if *rate == 0.0 {
            return at.clone();
        }
        let passed = self.source.elapsed().saturating_sub(*since);
        let exact = pace.times(&Fraction::whole(passed.as_nanos())).plus(at);
        exact.min(nanoseconds_to(last_instant()))
    }

    /// `exact` taken down to the millisecond, as told, and never below what
    /// was told before.
    fn tell(&mut self, exact: SystemTime) -> SystemTime {
        let reading = whole_milliseconds_down(exact);
        let told = self.told.map_or(reading, |told| told.max(reading));
        self.told = Some(told);
        told
    }

    /// A simulated clock goes on from `exact` at its rate, from now.
    fn go_on_from(&mut self, exact: &Fraction) {
        let now = self.source.elapsed();
        if let Kind::Simulated { at, since, .. } = &mut self.kind {
            (*at, *since) = (exact.reduced(), now);
        }
    }

    /// A simulated clock goes on from where it is at `new`, from now.
    fn set_rate(&mut self, new: f64) {
        let exact = self.exact();
        self.go_on_from(&exact);
        if let Kind::Simulated { rate, pace, .. } = &mut self.kind {
            (*rate, *pace) = (new, Fraction::of_rate(new));
        }
    }
}

/// `time` in nanoseconds since 1970, which no reading of a simulated clock
/// is before.
fn nanoseconds_to(time: SystemTime) -> Fraction {
    let since = time.duration_since(SystemTime::UNIX_EPOCH);
    Fraction::whole(since.unwrap_or_default().as_nanos())
}

/// A length of `nanos` nanoseconds: the longest length there is for one past
/// what a length holds.
fn nanoseconds(nanos: u128) -> Duration {
    let seconds = u64::try_from(nanos / 1_000_000_000);
    seconds.map_or(Duration::MAX, |seconds| {
        Duration::new(seconds, (nanos % 1_000_000_000) as u32)
    })
}

/// The instant `nanos` nanoseconds after 1970, `None` for past every instant
/// there is.
fn instant_at(nanos: Option<u128>) -> Option<SystemTime> {
    SystemTime::UNIX_EPOCH.checked_add(nanoseconds(nanos?))
}

/// The last instant a net's clock keeps, 9999-12-31T23:59:59.999Z: an
/// instant on the wire has a year of four digits. A clock does not start
/// or advance past it, and holds there; a timing or a deadline that
/// answers a later instant fails, and a recheck that would fall later is
/// never due.
pub(crate) fn last_instant() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_millis(253_402_300_799_999)
}

/// `time` taken down to the whole millisecond at or before it.
pub(crate) fn whole_milliseconds_down(time: SystemTime) -> SystemTime {
    match time.duration_since(SystemTime::UNIX_EPOCH) {
        Ok(after) => time - Duration::from_nanos(u64::from(after.subsec_nanos() % 1_000_000)),
        Err(before) => {
            let over = before.duration().subsec_nanos() % 1_000_000;
            if over == 0 {
                time
            } else {
                time.checked_sub(Duration::from_nanos(u64::from(1_000_000 - over)))
                    .unwrap_or(time)
            }
        }
    }
}

/// `time` taken up to the whole millisecond at or after it: a time worked
/// out between two is the later, so that nothing is early.
pub(crate) fn whole_milliseconds_up(time: SystemTime) -> SystemTime {
    let down = whole_milliseconds_down(time);
    if down == time {
        time
    } else {
        down.checked_add(Duration::from_millis(1)).unwrap_or(down)
    }
}

/// `time` as a message writes an instant: ISO 8601 in UTC, to the
/// millisecond, as the wire writes one.
pub(crate) fn written(time: SystemTime) -> String {
    let millis = match time.duration_since(SystemTime::UNIX_EPOCH) {
        Ok(after) => i128::try_from(after.as_millis()).unwrap_or(i128::MAX),
        Err(before) => -i128::try_from(before.duration().as_millis()).unwrap_or(i128::MAX),
    };
    let days = millis.div_euclid(86_400_000);
    let of_day = millis.rem_euclid(86_400_000);
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        of_day / 3_600_000,
        of_day / 60_000 % 60,
        of_day / 1_000 % 60,
        of_day % 1_000
    )
}

/// The instant `text` writes as the wire writes one,
/// `YYYY-MM-DDTHH:MM:SS.mmmZ`, or without its fraction: `None` for any
/// other text, a date or a time that does not exist, and an instant before
/// 1970.
#[cfg(feature = "serde")]
pub(crate) fn read_written(text: &str) -> Option<SystemTime> {
    let bytes = text.as_bytes();
    let digits = |from: usize, to: usize| -> Option<i128> {
        let part = bytes.get(from..to)?;
        part.iter().all(u8::is_ascii_digit).then(|| {
            part.iter()
                .fold(0, |sum, &digit| sum * 10 + i128::from(digit - b'0'))
        })
    };
    let at = |index: usize, byte: u8| bytes.get(index) == Some(&byte);
    if !(at(4, b'-') && at(7, b'-') && at(10, b'T') && at(13, b':') && at(16, b':')) {
        return None;
    }
    let milli = match bytes.len() {
        20 if at(19, b'Z') => 0,
        24 if at(19, b'.') && at(23, b'Z') => digits(20, 23)?,
        _ => return None,
    };
    let (year, month, day) = (digits(0, 4)?, digits(5, 7)?, digits(8, 10)?);
    let (hour, minute, second) = (digits(11, 13)?, digits(14, 16)?, digits(17, 19)?);
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days_in_month = match month {
        2 if leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    if year < 1970
        || !(1..=12).contains(&month)
        || !(1..=days_in_month).contains(&day)
        || hour > 23
        || minute > 59
        || second > 59
    {
        return None;
    }
    // Howard Hinnant's `days_from_civil`, the inverse of
    // `civil_from_days`.
    let shifted = if month <= 2 { year - 1 } else { year };
    let era = shifted.div_euclid(400);
    let yoe = shifted - era * 400;
    let doy = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let millis = ((days * 24 + hour) * 60 + minute) * 60_000 + second * 1_000 + milli;
    SystemTime::UNIX_EPOCH.checked_add(Duration::from_millis(u64::try_from(millis).ok()?))
}

/// The proleptic Gregorian date of the day `days` after 1970-01-01.
fn civil_from_days(days: i128) -> (i128, i128, i128) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i128::from(month <= 2);
    (year, month, day)
}

// ----- what is due -----------------------------------------------------------

/// The earliest thing due in a tree: a timed transition that is enabled,
/// due at its due instant, the recheck of a transition that reads external
/// state, due when its answer runs out, or the deadline of a firing in
/// flight.
#[derive(Debug, Clone)]
pub(crate) struct Due {
    pub(crate) at: SystemTime,
    pub(crate) transition: TransitionId,
    pub(crate) name: String,
    pub(crate) net: NetId,
    pub(crate) path: Vec<PathStep>,
    pub(crate) kind: DueKind,
}

/// What is due at an instant on a net's clock, as a clock wait's
/// [`what`](crate::ClockWaiting::what) names it: a timed transition's
/// firing, a recheck, a firing's net-time deadline or its next try, the
/// last two with the firing's id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum DueKind {
    /// A [timed](crate::timing) transition, enabled, is due to fire.
    Fire,
    /// A transition that reads external state is due to be asked again
    /// ([`ExternalState::recheck_every`](crate::ExternalState::recheck_every)).
    Recheck,
    /// This firing reaches its
    /// [net-time deadline](crate::TransitionBuilder::net_time_deadline),
    /// which happens once the firing has ended.
    Deadline(crate::ids::FiringId),
    /// The next try of this firing between tries is due, which happens
    /// once it is launched or the firing has ended.
    Try(crate::ids::FiringId),
}

impl DueKind {
    /// The firing a deadline or a try is of; `None` for a timed
    /// transition's firing and a recheck.
    pub fn firing(self) -> Option<crate::ids::FiringId> {
        match self {
            DueKind::Deadline(firing) | DueKind::Try(firing) => Some(firing),
            DueKind::Fire | DueKind::Recheck => None,
        }
    }
}

impl Due {
    /// The refusal of an advance on a clock that reads `now`, the way to
    /// what is due named from `net`, the net asked.
    fn refusal(self, now: SystemTime, net: &Net) -> DueFirst {
        DueFirst {
            net: self.net,
            transition: self.transition,
            due: self.at,
            also: Box::default(),
            name: self.name.into(),
            names: net.way_names(&self.path),
            path: self.path,
            reached: self.at <= now,
            kind: self.kind,
        }
    }
}

// ----- the clock, asked of a net ---------------------------------------------

impl Net {
    /// The reading of the net's clock: an instant, a whole millisecond. Of
    /// a net inside another, in a subnet place or carried by a token, the
    /// reading of the outermost net's clock, which the whole tree goes by.
    ///
    /// The reading never goes back: on the real clock, when the machine's
    /// time of day is set back, it holds until that passes it again.
    pub fn now(&self) -> SystemTime {
        self.clock.now()
    }

    /// The real time until the net's clock reads `at`, as it moves now: zero
    /// once it does, never short, and `None` on a clock that stands still
    /// before it. Hidden: for the runner, which wakes then; its name is not
    /// settled.
    #[doc(hidden)]
    pub fn real_time_until(&self, at: SystemTime) -> Option<Duration> {
        self.clock.shared().real_time_until(at)
    }

    /// The rate of the net's clock, for a simulated one: how fast it runs
    /// against real time ([`Clock::rate`]). `None` for the real clock.
    pub fn clock_rate(&self) -> Option<f64> {
        self.clock.shared().rate()
    }

    /// The source of real time the net's clock reads: what its real-time
    /// limits, the time its transition functions have left and its runs'
    /// pace read too. A program that times the net's firings itself reads
    /// it here, as the runner does, which wakes for a firing's real-time
    /// limit on this source.
    pub fn real_time(&self) -> RealTime {
        self.clock.real_time()
    }

    /// The real time the transition function of firing `firing` of this net
    /// took, on the net's [source](Net::real_time), from the launch of the
    /// try that landed until the function returned, asked as its
    /// [`Landed`](crate::Event::Landed) is told; `None` for any other
    /// firing.
    ///
    /// Hidden: for the runner crate, which tells it with that line.
    #[doc(hidden)]
    pub fn function_took(&self, firing: crate::ids::FiringId) -> Option<Duration> {
        let (landing, took) = self.landing_took?;
        (landing == firing).then_some(took)
    }

    /// Moves a simulated clock forward to the next time anything in the
    /// tree is due ([`next_due`](Net::next_due)), and hands back the new
    /// reading. It fires and launches nothing. What can be due, in this net
    /// or any net inside it, at any depth, held by a firing or not, in a
    /// place a step enters or not: a [timed](crate::timing) transition that
    /// is enabled, due at its due instant, which has happened once it is
    /// chosen to fire or stops being enabled; and the recheck of a
    /// transition that reads external state
    /// ([`ExternalState::recheck_every`](crate::ExternalState::recheck_every)),
    /// once asked: due when its answer runs out, it has happened once the
    /// transition is asked again, in its net's next piece of work, also
    /// where that asking fails, which sets no next one; and the
    /// [net-time deadline](crate::TransitionBuilder::net_time_deadline) of
    /// a firing in flight, which has happened once the firing has ended,
    /// landed or failed; and the next try of a firing between tries. Among
    /// instants alike, the net's own comes first, then those inside in the
    /// order the tree is walked; within a net, the due instants of timed
    /// transitions in the order the transitions are declared, then the
    /// rechecks in that order, then the deadlines by firing id, then the
    /// tries by firing id. On a clock that moves and has
    /// passed it already, it changes nothing.
    ///
    /// # Errors
    ///
    /// As [`advance_to`](Net::advance_to), and [`NetError::NothingDue`]
    /// when nothing in the tree is due.
    pub fn advance(&mut self) -> Result<SystemTime, NetError> {
        self.may_move_clock("advancing the clock")?;
        let shared = self.clock.shared();
        let due = self.first_due();
        let now = shared.now();
        if shared.rate() == Some(0.0) && due.as_ref().is_some_and(|due| due.at <= now) {
            return Err(self.due_refusal(now, None));
        }
        let Some(due) = due else {
            return Err(NetError::NothingDue);
        };
        Ok(shared.go_on_to(due.at))
    }

    /// Moves a simulated clock forward to `to`, and hands back the new
    /// reading, a whole millisecond. It fires and launches nothing. To the
    /// reading itself is allowed and changes nothing, whatever is due.
    ///
    /// On a clock that stands still (rate 0), a move is refused while
    /// anything due has not happened, and past the next time anything is
    /// due, compared with `to` to the nanosecond (see
    /// [`advance`](Net::advance)): so a history depends on the net alone,
    /// however the clock was moved. The refusal tells everything due that
    /// the move would pass, the earliest first. To the next time anything is
    /// due exactly is allowed. On a clock that moves, it is never refused
    /// for what is due, and what it passes is late.
    ///
    /// # Errors
    ///
    /// [`NetError::NotOutermost`] for a net inside another, whose clock is
    /// moved through the outermost net; [`NetError::ClockNotSimulated`] on
    /// the real clock; [`NetError::BeforeNow`] for an instant before the
    /// reading; [`NetError::PastLastInstant`] for one after
    /// 9999-12-31T23:59:59.999Z, the last instant a clock keeps;
    /// [`NetError::DueFirst`] as above. Nothing changed.
    pub fn advance_to(&mut self, to: SystemTime) -> Result<SystemTime, NetError> {
        self.may_move_clock("advancing the clock")?;
        let shared = self.clock.shared();
        let now = shared.now();
        if to < now {
            return Err(NetError::BeforeNow { to, now });
        }
        self.advance_from(&shared, |exact| exact.max(nanoseconds_to(to)))
    }

    /// Moves a simulated clock forward by `by`, which may be a fraction of
    /// a second, and hands back the new reading, a whole millisecond, as
    /// [`advance_to`](Net::advance_to) does: by nothing it changes nothing,
    /// whatever is due.
    ///
    /// # Errors
    ///
    /// As [`advance_to`](Net::advance_to), but for an instant before the
    /// reading, which a length never reaches.
    pub fn advance_by(&mut self, by: Duration) -> Result<SystemTime, NetError> {
        self.may_move_clock("advancing the clock")?;
        let shared = self.clock.shared();
        self.advance_from(&shared, |exact| exact.plus(&Fraction::whole(by.as_nanos())))
    }

    /// Changes the rate of a simulated clock: the reading is the same just
    /// before and just after.
    ///
    /// # Errors
    ///
    /// [`NetError::NotOutermost`] for a net inside another;
    /// [`NetError::ClockNotSimulated`] on the real clock;
    /// [`NetError::InvalidClockRate`] for a rate that is not a finite
    /// number 0 or more. Nothing changed.
    pub fn set_clock_rate(&mut self, rate: f64) -> Result<(), NetError> {
        self.may_move_clock("setting the clock's rate")?;
        if !valid_rate(rate) {
            return Err(NetError::InvalidClockRate { rate });
        }
        let shared = self.clock.shared();
        let mut reading = shared.lock();
        reading.read();
        reading.set_rate(rate + 0.0);
        drop(reading);
        shared.moved();
        Ok(())
    }

    /// Gives a net made already the clock `clock` makes, in place of its
    /// own, as [`NetBuilder::clock`](crate::NetBuilder::clock) gives one
    /// as a net is built: for a program handed a net built elsewhere, such
    /// as a runner that loads a net a factory built. The clock reads the
    /// source this net's clock read, unless `clock` names one. Every net
    /// inside goes by it, and what each waits for starts over, since an
    /// instant of another clock means nothing on this one.
    ///
    /// # Errors
    ///
    /// [`NetError::NotOutermost`] for a net inside another, which goes by
    /// the outermost net's clock; [`NetError::InvalidClockRate`] for a
    /// setting whose rate is refused ([`Clock::rate`]), and
    /// [`NetError::InvalidClockStart`] for one whose start is
    /// ([`Clock::simulated`]); then [`NetError::InFlight`] while a firing of
    /// this net or of any net inside it is reserved or in flight, as an
    /// import of a marking is refused, its `path` naming the way down to
    /// the first found in the order the tree is walked. Nothing changed.
    pub fn set_clock(&mut self, clock: Clock) -> Result<(), NetError> {
        self.outermost_for("setting the clock")?;
        if let Some(rate) = clock.refused_rate() {
            return Err(NetError::InvalidClockRate { rate });
        }
        if let Some(start) = clock.refused_start() {
            return Err(NetError::InvalidClockStart { start });
        }
        self.check_landed_in_tree()?;
        let shared = self.clock.shared();
        let made = clock.made(shared.real_time());
        *shared.lock() = made;
        self.restart_waits();
        Ok(())
    }

    /// How far a run until an instant that is asked of a net inside this one
    /// may move its clock ([`HorizonForRunsInside`]).
    ///
    /// # Errors
    ///
    /// [`NetError::NotOutermost`] for a net inside another: it is the
    /// outermost net's.
    pub fn horizon_for_runs_inside(&self) -> Result<HorizonForRunsInside, NetError> {
        let act = "reading how far a run of a net inside may move the clock";
        self.outermost_for(act)?;
        Ok(self.clock.horizon().unwrap_or_default())
    }

    /// Sets how far a run until an instant that is asked of a net inside this
    /// one may move its clock, from the next such run on
    /// ([`HorizonForRunsInside`]). It cannot change while one goes, which
    /// borrows this net until it ends.
    ///
    /// The net keeps it as it is given another clock
    /// ([`set_clock`](Net::set_clock)), and a duplicate has it too. No save
    /// holds it: a net restored has what its template builds it with. A net
    /// taken out of its tree has the default, to any instant.
    ///
    /// # Errors
    ///
    /// [`NetError::NotOutermost`] for a net inside another. Nothing changed.
    pub fn set_horizon_for_runs_inside(
        &mut self,
        horizon: HorizonForRunsInside,
    ) -> Result<(), NetError> {
        self.outermost_for("setting how far a run of a net inside may move the clock")?;
        self.clock.set_horizon(horizon);
        Ok(())
    }

    // ----- internals ------------------------------------------------------

    /// Refuses `act`, which only the outermost net of a tree is asked for, of a
    /// net inside another.
    pub(crate) fn outermost_for(&self, act: &'static str) -> Result<(), NetError> {
        match self.clock.is_inside() {
            true => Err(NetError::NotOutermost { net: self.id, act }),
            false => Ok(()),
        }
    }

    /// Refuses `act`, which moves the clock or sets its rate, of a net inside
    /// another, and on the real clock.
    fn may_move_clock(&self, act: &'static str) -> Result<(), NetError> {
        self.outermost_for(act)?;
        if self.clock.shared().rate().is_none() {
            return Err(NetError::ClockNotSimulated);
        }
        Ok(())
    }

    /// The refusal of an advance to `to`, or without one to the next time
    /// anything is due, on a clock that stands still at `now`: everything
    /// due by the reading, or before `to`, the first leading, the others its
    /// [`also`](DueFirst::also).
    fn due_refusal(&self, now: SystemTime, to: Option<SystemTime>) -> NetError {
        let mut passed = self
            .every_due(&|at| at <= now || to.is_some_and(|to| at < to))
            .into_iter()
            .map(|due| due.refusal(now, self));
        let mut first = passed.next().expect("what the advance is refused for");
        *first.also = passed.collect();
        NetError::DueFirst(first)
    }

    /// Moves the clock to where `to` takes its exact reading: refused past the
    /// [last instant](last_instant) a clock keeps, and on a clock that
    /// stands still while anything due has not happened, and past the next
    /// time anything is due. A move that moves nothing is never refused for
    /// what is due: it changes nothing.
    fn advance_from(
        &self,
        shared: &Arc<SharedClock>,
        to: impl FnOnce(Fraction) -> Fraction,
    ) -> Result<SystemTime, NetError> {
        let due = if shared.rate() == Some(0.0) {
            self.first_due()
        } else {
            None
        };
        let now = shared.now();
        let mut reading = shared.lock();
        let exact = reading.exact();
        let target = to(exact.clone());
        let to = instant_at(target.down());
        if target > nanoseconds_to(last_instant()) {
            return Err(NetError::PastLastInstant {
                to: to.unwrap_or_else(|| last_instant() + Duration::from_millis(1)),
            });
        }
        if target == exact {
            return Ok(reading.read());
        }
        if let Some(due) = due
            && (due.at <= now || target > nanoseconds_to(due.at))
        {
            // What is due may be worked out by the clock's reading.
            drop(reading);
            return Err(self.due_refusal(now, to));
        }
        reading.go_on_from(&target);
        shared.moved();
        Ok(reading.read())
    }

    /// Goes by `shared`, the clock of the tree this net enters, and so does
    /// every net inside it: what each waits for starts over, since an
    /// instant of another clock means nothing on this one, and the calls on
    /// threads each counts come into the tree's count. Nothing changes for
    /// a net that goes by it already, nor inside it.
    pub(crate) fn enter_clock(&self, shared: &Arc<SharedClock>) {
        if self.clock.enter(shared) {
            self.forget_timed();
            self.functions_enter(shared);
            self.each_net_within(&mut |_, inner| inner.enter_clock(shared));
        }
    }

    /// Notes that the transition functions of this net's own, of its firings
    /// in flight and its abandoned ones, are in the tree whose clock is
    /// `shared` from now: their returns call what its outermost net was
    /// given, and their calls on threads count there, and out of the tree
    /// they were counted in.
    fn functions_enter(&self, shared: &Arc<SharedClock>) {
        self.each_own_watch(&mut |watch, _| watch.enter(shared));
        let flights = self.transitions.iter().flat_map(|slot| slot.flights.iter());
        let counted = flights.filter_map(|flight| flight.counted.as_ref()).chain(
            self.abandoned
                .iter()
                .filter_map(|each| each.counted.as_ref()),
        );
        for each in counted {
            each.move_to(shared);
        }
    }

    /// Whether this net goes by `shared` already.
    pub(crate) fn goes_by(&self, shared: &Arc<SharedClock>) -> bool {
        Arc::ptr_eq(&self.clock.shared(), shared)
    }

    /// Makes every net inside this one go by this net's clock.
    pub(crate) fn share_clock_within(&self) {
        let shared = self.clock.shared();
        self.each_net_within(&mut |_, inner| inner.enter_clock(&shared));
    }

    /// Starts over what this net and every net inside it wait for, after
    /// the clock was made again: every start of a timed transition is the
    /// reading now.
    pub(crate) fn restart_waits(&self) {
        self.forget_timed();
        self.each_net_within(&mut |_, inner| inner.restart_waits());
    }

    /// This net, carried by a token taken out of its tree, leaves the tree
    /// with every net inside it: it is the outermost net of a tree of its
    /// own, going by a copy of the clock it went by, which the old tree's
    /// clock moves no more. The copy reads the same instants, so every
    /// wait, and every answer kept until an instant, holds as it was. The
    /// copy counts its pieces of work afresh, so what a designer's function
    /// failed with in one of the old tree's is forgotten
    /// ([`forget_raised`](Net::forget_raised)). The calls on threads it and
    /// the nets inside it count go with them, out of the old tree's count
    /// and into the new one's. What this net was given to call as a
    /// transition function returns is the new tree's.
    pub(crate) fn leave_tree(&self) {
        let copy = self.clock.leave();
        copy.set_wake(self.wake.as_ref());
        self.forget_raised();
        self.functions_enter(&copy);
        self.each_net_within(&mut |_, inner| inner.follow_clock(&copy));
    }

    /// Goes by `copy`, with every net inside it: see
    /// [`leave_tree`](Net::leave_tree).
    fn follow_clock(&self, copy: &Arc<SharedClock>) {
        self.clock.follow(copy);
        self.forget_raised();
        self.functions_enter(copy);
        self.each_net_within(&mut |_, inner| inner.follow_clock(copy));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(millis: u64, nanos: u32) -> SystemTime {
        SystemTime::UNIX_EPOCH
            + Duration::from_millis(millis)
            + Duration::from_nanos(u64::from(nanos))
    }

    #[test]
    fn an_instant_is_taken_down_or_up_to_the_millisecond() {
        assert_eq!(whole_milliseconds_down(at(5, 999_999)), at(5, 0));
        assert_eq!(whole_milliseconds_up(at(5, 1)), at(6, 0));
        assert_eq!(whole_milliseconds_up(at(5, 0)), at(5, 0));
    }

    #[test]
    fn an_instant_before_1970_is_taken_down_too() {
        let before = SystemTime::UNIX_EPOCH - Duration::from_nanos(1_500_000);
        assert_eq!(
            whole_milliseconds_down(before),
            SystemTime::UNIX_EPOCH - Duration::from_millis(2)
        );
    }

    /// The reading a net tells never goes back: when the time of day of a
    /// real clock's source is set back, it holds until the time of day
    /// passes it again.
    #[test]
    fn the_real_clock_holds_while_the_time_of_day_is_set_back() {
        let hand = ManualTime::new(at(10_000, 0));
        let clock = NetClock::new(&Clock::real().source(hand.clone()), Default::default());
        assert_eq!(clock.now(), at(10_000, 0));
        hand.lock().time_of_day = at(4_000, 0);
        assert_eq!(clock.now(), at(10_000, 0), "it holds");
        hand.move_on(Duration::from_millis(6_001));
        assert_eq!(clock.now(), at(10_001, 0), "and goes on once passed");
    }

    #[test]
    fn an_instant_is_written_as_the_wire_writes_one() {
        assert_eq!(written(at(0, 0)), "1970-01-01T00:00:00.000Z");
        assert_eq!(
            written(at(1_791_020_102_413, 600_000)),
            "2026-10-03T09:35:02.413Z"
        );
    }
}
