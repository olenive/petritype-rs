//! When a timed transition is due: its timing.
//!
//! A transition may declare a [`Timing`]
//! ([`TransitionBuilder::timing`](crate::TransitionBuilder::timing)): a
//! function handed the instant the transition became enabled, its
//! **start**, that answers the instant it is **due**. The engine notes, as
//! each change of the net is whole, whether each timed transition is
//! enabled, keeps its start while it stays so and sets it again each time
//! it is chosen to fire; the transition is firable once the net's clock
//! reads its due instant (its status's
//! [`enabled_since`](crate::TransitionStatus::enabled_since) and
//! [`due`](crate::TransitionStatus::due)).
//!
//! Three timings are standard and need no time zone data:
//! [`after`](Timing::after), [`every`](Timing::every) and
//! [`daily_at`](Timing::daily_at). A designer's own is
//! [`Timing::function`]: it is handed the start and the net's parameters it
//! names, as a guard is, and keeps nothing between calls, which its type
//! (`Fn`, `Send + Sync`) holds it to. A schedule that follows a named time
//! zone and its summer time is such a function.
//!
//! The same functions declare a transition's net-time deadline
//! ([`TransitionBuilder::net_time_deadline`](crate::TransitionBuilder::net_time_deadline)),
//! handed the instant of a firing's launch in place of the start, and the
//! wait between the tries of a firing
//! ([`TransitionBuilder::wait_between_tries`](crate::TransitionBuilder::wait_between_tries)),
//! handed the instant a try was found failed. A wait has two more:
//! [`doubling`](Timing::doubling), and a designer's
//! [`wait_function`](Timing::wait_function), handed the number of the try
//! too; neither is a transition's timing or deadline.
//!
//! A due instant is a whole millisecond, an answer between two taken up to
//! the later, never before the start, and never after
//! 9999-12-31T23:59:59.999Z, the last instant a clock keeps: a timing that
//! answers a later one fails.
//!
//! A timing that failed is asked again, for the same start, by the next
//! choice, step, round of a run or reading of where the transition stands,
//! also where it failed between two of these, as a net is built or a token
//! is put. Until then its failure stands, also for another transition that is
//! given the same timing and enabled at the same start.
//!
//! A designer's timing given to several transitions of a net is asked once
//! for all of them that have the same start.
//!
//! ```
//! use std::time::{Duration, SystemTime};
//! use petritype::{Clock, Lent, NetBuilder, TakeArc, Timing};
//!
//! let nine = SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000);
//! let mut b = NetBuilder::new();
//! b.clock(Clock::simulated(nine));
//! let mail = b.place::<u32>("Mail");
//! b.seed(mail, [1]);
//! let send = b
//!     .transition("Send", (TakeArc::new(mail).named("mail"),), (), |_: Lent<u32>| {})
//!     .timing(Timing::after(Duration::from_secs(30)))
//!     .id();
//! let mut net = b.build()?;
//!
//! let status = net.transition_status(send).expect("a transition of the net");
//! assert_eq!(status.enabled_since, Some(nine));
//! assert_eq!(status.due, Some(nine + Duration::from_secs(30)));
//! assert_eq!(net.fire(None)?, None, "not due yet");
//! assert_eq!(net.advance()?, nine + Duration::from_secs(30));
//! let firing = net.fire(None)?.expect("due now");
//! assert_eq!(firing.due_at(), Some(nine + Duration::from_secs(30)));
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

use std::any::TypeId;
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use crate::arity::for_each_arity;
use crate::clock::{SystemTime, last_instant, whole_milliseconds_up, written};
use crate::filter::{FunctionId, Parameter};
use crate::param::{ParamSlot, param_slot};
use crate::sealed::{
    ErasedTiming, ErasedTimingFn, ErasedWait, ErasedWaitFn, GuardArg, GuardInput, Handed,
    TimingFnSealed, WaitFnSealed,
};

/// A transition's timing: when it is due, worked out from the instant it
/// became enabled, its start. See the [module docs](self).
///
/// The standard ones carry their arguments, each a fixed value or a net
/// parameter by its name ([`TimingArgument`]); a fixed argument that cannot
/// be one is refused when the net is built
/// ([`BuildError::TimingRefused`](crate::BuildError::TimingRefused)), and a
/// parameter's value is checked each time it is read: one it cannot use
/// fails the timing, as a timing function that fails does.
///
/// Its [`Display`](fmt::Display) is the row a drawing gives it: `after
/// 30s`, `every 5min`, `every 1min from 2027-01-01T00:00:07.000Z`, `daily
/// at 08:00 +01:00`, a designer's function by its name, and a parameter in
/// angle brackets, `after <wait>`. A length is written in the largest of
/// `d`, `h`, `min`, `s` and `ms` it is whole in, zero as `0s`, as a
/// recheck's interval is drawn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Timing {
    pub(crate) kind: Kind,
}

/// What a timing is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    After(TimingArgument<Duration>),
    Every {
        length: TimingArgument<Duration>,
        anchor: Option<TimingArgument<SystemTime>>,
    },
    DailyAt {
        time: TimingArgument<String>,
        utc_offset: TimingArgument<String>,
    },
    /// A wait between tries alone: the length, doubled after each try.
    Doubling(TimingArgument<Duration>),
    Function(TimingFunction),
}

/// An argument of a standard timing: a fixed value, or the net parameter
/// of this name, of the argument's type (a [`Duration`] for a length, a
/// [`SystemTime`] for an anchor, a [`String`] for a time of day or an
/// offset), read each time the due instant is worked out.
///
/// Made from a value by `From`, and from a [`Parameter`].
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum TimingArgument<T> {
    /// A fixed value.
    Value(T),
    /// The current value of the net parameter of this name.
    Parameter(String),
}

impl<T> From<Parameter> for TimingArgument<T> {
    fn from(parameter: Parameter) -> TimingArgument<T> {
        TimingArgument::Parameter(parameter.name().to_owned())
    }
}

impl From<Duration> for TimingArgument<Duration> {
    fn from(length: Duration) -> TimingArgument<Duration> {
        TimingArgument::Value(length)
    }
}

impl From<SystemTime> for TimingArgument<SystemTime> {
    fn from(instant: SystemTime) -> TimingArgument<SystemTime> {
        TimingArgument::Value(instant)
    }
}

impl From<&str> for TimingArgument<String> {
    fn from(text: &str) -> TimingArgument<String> {
        TimingArgument::Value(text.to_owned())
    }
}

impl From<String> for TimingArgument<String> {
    fn from(text: String) -> TimingArgument<String> {
        TimingArgument::Value(text)
    }
}

impl<T: Clone + 'static> TimingArgument<T> {
    /// Its value now: the fixed one, or the parameter's, `None` for a
    /// parameter the net does not have at this type, which the build
    /// refuses.
    fn read(&self, params: &[ParamSlot]) -> Option<T> {
        match self {
            TimingArgument::Value(value) => Some(value.clone()),
            TimingArgument::Parameter(name) => {
                param_slot(params, name)?.value.downcast_ref::<T>().cloned()
            }
        }
    }

    /// The parameter it names, if it names one.
    fn parameter(&self) -> Option<&str> {
        match self {
            TimingArgument::Value(_) => None,
            TimingArgument::Parameter(name) => Some(name),
        }
    }

    /// Refuses it when it names a parameter the net lacks, or one of
    /// another type than `T`; checks a fixed value with `check`.
    fn checked(
        &self,
        params: &[ParamSlot],
        check: impl FnOnce(&T) -> Result<(), TimingRefusal>,
    ) -> Result<(), TimingRefusal> {
        match self {
            TimingArgument::Value(value) => check(value),
            TimingArgument::Parameter(name) => match param_slot(params, name) {
                None => Err(TimingRefusal::NoSuchParameter { name: name.clone() }),
                Some(param) if param.type_id != TypeId::of::<T>() => {
                    Err(TimingRefusal::ParameterType {
                        name: name.clone(),
                        wants: std::any::type_name::<T>(),
                        has: param.type_name,
                    })
                }
                Some(_) => Ok(()),
            },
        }
    }
}

/// What a [`Timing`] is, as [`Timing::info`] reads it: one of the standard
/// three with its arguments as declared, each a fixed value or a net
/// parameter by its name, or a designer's function.
///
/// `#[non_exhaustive]`: match with a `_` arm.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum TimingInfo<'a> {
    /// [`Timing::after`].
    After {
        /// Its length.
        length: &'a TimingArgument<Duration>,
    },
    /// [`Timing::every`].
    Every {
        /// Its length.
        length: &'a TimingArgument<Duration>,
        /// Its [anchor](Every::anchor), when one was given.
        anchor: Option<&'a TimingArgument<SystemTime>>,
    },
    /// [`Timing::daily_at`].
    DailyAt {
        /// The time of day, as given.
        time: &'a TimingArgument<String>,
        /// The offset from UTC, as given.
        utc_offset: &'a TimingArgument<String>,
    },
    /// [`Timing::doubling`]: a wait between tries alone.
    Doubling {
        /// The length after the first try.
        length: &'a TimingArgument<Duration>,
    },
    /// [`Timing::function`] or [`Timing::wait_function`]: a designer's
    /// function.
    Function(&'a TimingFunction),
}

/// [`Timing::every`] before it is given an anchor: a [`Timing`] by `Into`,
/// which [`TransitionBuilder::timing`](crate::TransitionBuilder::timing)
/// takes as it is.
#[derive(Clone, Debug, PartialEq, Eq)]
#[must_use]
pub struct Every {
    length: TimingArgument<Duration>,
    anchor: Option<TimingArgument<SystemTime>>,
}

impl Every {
    /// The instant the grid is laid from: due at a whole number of lengths
    /// from it, before it and after it. 1970-01-01T00:00:00Z unless given.
    pub fn anchor(mut self, anchor: impl Into<TimingArgument<SystemTime>>) -> Every {
        self.anchor = Some(anchor.into());
        self
    }
}

impl From<Every> for Timing {
    fn from(every: Every) -> Timing {
        Timing {
            kind: Kind::Every {
                length: every.length,
                anchor: every.anchor,
            },
        }
    }
}

impl Timing {
    /// Due `length` after the start. The length is 0 or more.
    pub fn after(length: impl Into<TimingArgument<Duration>>) -> Timing {
        Timing {
            kind: Kind::After(length.into()),
        }
    }

    /// Due at the first instant strictly after the start on the grid of
    /// instants a whole number of `length`s from the
    /// [anchor](Every::anchor). The length is more than 0: a length of 0
    /// is refused when the net is built, and a parameter that holds 0 fails
    /// the timing when it is read.
    pub fn every(length: impl Into<TimingArgument<Duration>>) -> Every {
        Every {
            length: length.into(),
            anchor: None,
        }
    }

    /// Due at the first instant strictly after the start at which the time
    /// of day, at the fixed offset `utc_offset` from UTC, is `time`. The
    /// time is the text `HH:MM` or `HH:MM:SS`; the offset is `+HH:MM` or
    /// `-HH:MM`, always given. No time zone names and no time zone data: a
    /// schedule that follows summer time is a [function](Timing::function).
    pub fn daily_at(
        time: impl Into<TimingArgument<String>>,
        utc_offset: impl Into<TimingArgument<String>>,
    ) -> Timing {
        Timing {
            kind: Kind::DailyAt {
                time: time.into(),
                utc_offset: utc_offset.into(),
            },
        }
    }

    /// A designer's timing: `f`, named `name`, handed the start and then
    /// the parameters of the net `asks` names, in that order, each by
    /// reference, `&T`; `("period",)` for one, `()` for none. It answers
    /// the instant the transition is due, `None` when it cannot, which
    /// fails the timing. It reads no tokens, no places and no clock, keeps
    /// nothing between calls, and gives the same answer for the same start
    /// and parameters. What each argument's type must be is checked when
    /// the net is built
    /// ([`BuildError::TimingRefused`](crate::BuildError::TimingRefused)).
    ///
    /// ```
    /// use std::time::{Duration, SystemTime};
    /// use petritype::Timing;
    ///
    /// let twice = Timing::function("twice the wait", ("wait",), |start: SystemTime, wait: &Duration| {
    ///     start.checked_add(*wait * 2)
    /// });
    /// assert_eq!(twice.to_string(), "twice the wait");
    /// ```
    pub fn function<Names, Args, F>(name: impl Into<String>, asks: Names, f: F) -> Timing
    where
        F: TimingFn<Names, Args> + 'static,
    {
        let ErasedTiming { asks, handed, call } = TimingFnSealed::erase(f, asks);
        Timing {
            kind: Kind::Function(TimingFunction {
                name: name.into(),
                asks,
                handed,
                function: TypeId::of::<F>(),
                captures_nothing: size_of::<F>() == 0,
                call: Call::Start(call),
            }),
        }
    }

    /// A wait between tries alone: after try `n` the next is due `length`
    /// times 2 to the power `n - 1` after the start, the instant the try
    /// was found failed (1 s, 2 s, 4 s ... for a second), with no upper
    /// bound and nothing random. The length is more than 0: a length of 0
    /// is refused when the net is built, and a parameter that holds 0
    /// fails the wait when it is read. Refused as a transition's
    /// [timing](crate::TransitionBuilder::timing) or
    /// [deadline](crate::TransitionBuilder::net_time_deadline).
    ///
    /// ```
    /// use std::time::Duration;
    /// use petritype::Timing;
    ///
    /// assert_eq!(Timing::doubling(Duration::from_secs(1)).wait_words(), "waits 1s doubling");
    /// ```
    pub fn doubling(length: impl Into<TimingArgument<Duration>>) -> Timing {
        Timing {
            kind: Kind::Doubling(length.into()),
        }
    }

    /// A designer's wait between tries: `f`, named `name`, handed the
    /// instant the try was found failed, its start, the number of that try,
    /// 1 for the first, and then the parameters of the net `asks` names, as
    /// [`function`](Timing::function)'s are. It answers the instant the
    /// next try is due, `None` when it cannot, which fails the wait. Refused
    /// as a transition's [timing](crate::TransitionBuilder::timing) or
    /// [deadline](crate::TransitionBuilder::net_time_deadline).
    ///
    /// ```
    /// use std::time::{Duration, SystemTime};
    /// use petritype::Timing;
    ///
    /// let wait = Timing::wait_function("a second a try", (), |start: SystemTime, try_number: u32| {
    ///     start.checked_add(Duration::from_secs(u64::from(try_number)))
    /// });
    /// assert_eq!(wait.wait_words(), "waits a second a try");
    /// ```
    pub fn wait_function<Names, Args, F>(name: impl Into<String>, asks: Names, f: F) -> Timing
    where
        F: WaitFn<Names, Args> + 'static,
    {
        let ErasedWait { asks, handed, call } = WaitFnSealed::erase(f, asks);
        Timing {
            kind: Kind::Function(TimingFunction {
                name: name.into(),
                asks,
                handed,
                function: TypeId::of::<F>(),
                captures_nothing: size_of::<F>() == 0,
                call: Call::Try(call),
            }),
        }
    }

    /// The designer's function, for a timing that is one.
    pub fn function_info(&self) -> Option<&TimingFunction> {
        match &self.kind {
            Kind::Function(function) => Some(function),
            _ => None,
        }
    }

    /// What the timing is, with its arguments as declared: what a reader
    /// of the net's definition, a wire or a drawing, writes it from.
    ///
    /// ```
    /// use std::time::Duration;
    /// use petritype::{Parameter, Timing, TimingArgument, TimingInfo};
    ///
    /// let wait = Timing::after(Parameter::named("wait"));
    /// assert_eq!(
    ///     wait.info(),
    ///     TimingInfo::After { length: &TimingArgument::Parameter("wait".into()) }
    /// );
    /// let ten = Timing::from(Timing::every(Duration::from_secs(10)));
    /// assert!(matches!(ten.info(), TimingInfo::Every { anchor: None, .. }));
    /// ```
    pub fn info(&self) -> TimingInfo<'_> {
        match &self.kind {
            Kind::After(length) => TimingInfo::After { length },
            Kind::Every { length, anchor } => TimingInfo::Every {
                length,
                anchor: anchor.as_ref(),
            },
            Kind::DailyAt { time, utc_offset } => TimingInfo::DailyAt { time, utc_offset },
            Kind::Doubling(length) => TimingInfo::Doubling { length },
            Kind::Function(function) => TimingInfo::Function(function),
        }
    }

    /// The names of the net parameters it reads: a change of one works its
    /// due instant out again, from the same start.
    pub fn parameters(&self) -> Vec<&str> {
        match &self.kind {
            Kind::After(length) => length.parameter().into_iter().collect(),
            Kind::Every { length, anchor } => length
                .parameter()
                .into_iter()
                .chain(anchor.as_ref().and_then(TimingArgument::parameter))
                .collect(),
            Kind::DailyAt { time, utc_offset } => time
                .parameter()
                .into_iter()
                .chain(utc_offset.parameter())
                .collect(),
            Kind::Doubling(length) => length.parameter().into_iter().collect(),
            Kind::Function(function) => function.asks.iter().map(String::as_str).collect(),
        }
    }

    /// Whether it is a wait between tries alone, refused as a transition's
    /// timing or deadline: [`doubling`](Timing::doubling), or a designer's
    /// [`wait_function`](Timing::wait_function).
    pub fn is_wait_alone(&self) -> bool {
        match &self.kind {
            Kind::Doubling(_) => true,
            Kind::Function(function) => function.takes_try_number(),
            _ => false,
        }
    }

    /// The words a drawing gives it as the wait between tries, after the
    /// number of tries: `at once` for a wait of 0, `waits 30s`, `waits 1s
    /// doubling`, `waits until every 5min`, `waits until daily at 08:00
    /// +01:00`, and `waits` and a designer's function by its name; a
    /// parameter in angle brackets, as the timing's own row writes it.
    pub fn wait_words(&self) -> String {
        match &self.kind {
            Kind::After(TimingArgument::Value(length)) if length.is_zero() => {
                String::from("at once")
            }
            Kind::After(length) => format!("waits {}", length_or_parameter(length)),
            Kind::Doubling(length) => format!("waits {} doubling", length_or_parameter(length)),
            Kind::Every { .. } | Kind::DailyAt { .. } => format!("waits until {self}"),
            Kind::Function(function) => format!("waits {}", function.name),
        }
    }

    /// A length in the words a drawing writes it in, a timing's row and a
    /// recheck's interval alike: in the largest of `d`, `h`, `min`, `s` and
    /// `ms` in which it is a whole number; zero as `0s`; one that is no
    /// whole number of milliseconds in milliseconds with their fraction, to
    /// the nanosecond and with no trailing zeros. The one writer of these
    /// words, for any reader of a net to use.
    ///
    /// ```
    /// use std::time::Duration;
    /// use petritype::Timing;
    ///
    /// assert_eq!(Timing::length_words(Duration::from_secs(300)), "5min");
    /// assert_eq!(Timing::length_words(Duration::from_secs(90)), "90s");
    /// assert_eq!(Timing::length_words(Duration::from_micros(1_500)), "1.5ms");
    /// assert_eq!(Timing::length_words(Duration::ZERO), "0s");
    /// ```
    pub fn length_words(length: Duration) -> String {
        const UNITS: [(&str, u128); 5] = [
            ("d", 86_400_000_000_000),
            ("h", 3_600_000_000_000),
            ("min", 60_000_000_000),
            ("s", 1_000_000_000),
            ("ms", 1_000_000),
        ];
        let nanos = length.as_nanos();
        if nanos == 0 {
            return String::from("0s");
        }
        if let Some((unit, size)) = UNITS
            .into_iter()
            .find(|(_, size)| nanos.is_multiple_of(*size))
        {
            return format!("{}{unit}", nanos / size);
        }
        let fraction = format!("{:06}", nanos % 1_000_000);
        format!("{}.{}ms", nanos / 1_000_000, fraction.trim_end_matches('0'))
    }

    /// The due instant for `start`, the net's parameters `params`: a whole
    /// millisecond, never before the start. `None` when the timing fails:
    /// a parameter's value it cannot use, an instant after
    /// 9999-12-31T23:59:59.999Z, the last a clock keeps, or a designer's
    /// function that answers none.
    pub(crate) fn due(&self, start: SystemTime, params: &[ParamSlot]) -> Option<SystemTime> {
        self.answer(start, None, params)
    }

    /// The instant the next try is due, for this wait between tries: `start`
    /// the instant try `try_number` was found failed, the net's parameters
    /// `params`. A whole millisecond, never before the start; `None` when
    /// the wait fails, as [`due`](Timing::due) says.
    pub(crate) fn next_try_due(
        &self,
        start: SystemTime,
        try_number: u32,
        params: &[ParamSlot],
    ) -> Option<SystemTime> {
        self.answer(start, Some(try_number), params)
    }

    /// The due instant for `start` and, for a wait between tries, the
    /// number of the try that failed. A wait alone answers none as a
    /// timing, which the build never lets it be.
    fn answer(
        &self,
        start: SystemTime,
        try_number: Option<u32>,
        params: &[ParamSlot],
    ) -> Option<SystemTime> {
        let answer = match &self.kind {
            Kind::After(length) => start.checked_add(length.read(params)?)?,
            Kind::Every { length, anchor } => {
                let length = length.read(params)?;
                let anchor = match anchor {
                    Some(anchor) => anchor.read(params)?,
                    None => SystemTime::UNIX_EPOCH,
                };
                next_on_grid(start, length, anchor)?
            }
            Kind::DailyAt { time, utc_offset } => {
                let time = time_of_day(&time.read(params)?)?;
                let offset = utc_offset_of(&utc_offset.read(params)?)?;
                next_at_time_of_day(start, time, offset)?
            }
            Kind::Doubling(length) => {
                let length = length.read(params)?;
                if length.is_zero() {
                    return None;
                }
                start.checked_add(doubled(length, try_number?.checked_sub(1)?)?)?
            }
            Kind::Function(function) => function.ask(start, try_number, params)?,
        };
        let due = whole_milliseconds_up(answer.max(start));
        (due <= last_instant()).then_some(due)
    }

    /// Each fixed argument a timing cannot have, and each parameter the
    /// net lacks or has at another type, as the net is built. A designer's
    /// function is checked by its asks, apart.
    pub(crate) fn check(&self, params: &[ParamSlot]) -> Vec<TimingRefusal> {
        let not_zero = |refusal: TimingRefusal| {
            move |length: &Duration| match length.is_zero() {
                true => Err(refusal),
                false => Ok(()),
            }
        };
        let checked = match &self.kind {
            Kind::After(length) => [length.checked(params, |_| Ok(())), Ok(())],
            Kind::Every { length, anchor } => [
                length.checked(params, not_zero(TimingRefusal::ZeroLength)),
                anchor
                    .as_ref()
                    .map_or(Ok(()), |anchor| anchor.checked(params, |_| Ok(()))),
            ],
            Kind::DailyAt { time, utc_offset } => [
                time.checked(params, |text| match time_of_day(text) {
                    Some(_) => Ok(()),
                    None => Err(TimingRefusal::TimeOfDay { text: text.clone() }),
                }),
                utc_offset.checked(params, |text| match utc_offset_of(text) {
                    Some(_) => Ok(()),
                    None => Err(TimingRefusal::UtcOffset { text: text.clone() }),
                }),
            ],
            Kind::Doubling(length) => [
                length.checked(params, not_zero(TimingRefusal::DoublingFromZero)),
                Ok(()),
            ],
            Kind::Function(_) => [Ok(()), Ok(())],
        };
        checked.into_iter().filter_map(Result::err).collect()
    }
}

/// `length` doubled `times` times; `None` where a [`Duration`] does not hold
/// it, longer than any time a clock keeps.
fn doubled(length: Duration, times: u32) -> Option<Duration> {
    const SECOND: u128 = 1_000_000_000;
    let nanos = length.as_nanos().checked_mul(2u128.checked_pow(times)?)?;
    let seconds = u64::try_from(nanos / SECOND).ok()?;
    Some(Duration::new(seconds, (nanos % SECOND) as u32))
}

/// A length in a drawing's words, or a parameter in angle brackets.
fn length_or_parameter(length: &TimingArgument<Duration>) -> String {
    match length {
        TimingArgument::Value(length) => Timing::length_words(*length),
        TimingArgument::Parameter(name) => format!("<{name}>"),
    }
}

/// The row a drawing gives the timing.
impl fmt::Display for Timing {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        use length_or_parameter as length;
        fn text(text: &TimingArgument<String>) -> String {
            match text {
                TimingArgument::Value(text) => text.clone(),
                TimingArgument::Parameter(name) => format!("<{name}>"),
            }
        }
        match &self.kind {
            Kind::After(after) => write!(f, "after {}", length(after)),
            Kind::Every {
                length: every,
                anchor,
            } => {
                write!(f, "every {}", length(every))?;
                match anchor {
                    Some(TimingArgument::Value(anchor)) => write!(f, " from {}", written(*anchor)),
                    Some(TimingArgument::Parameter(name)) => write!(f, " from <{name}>"),
                    None => Ok(()),
                }
            }
            Kind::DailyAt { time, utc_offset } => {
                write!(f, "daily at {} {}", text(time), text(utc_offset))
            }
            Kind::Doubling(doubling) => write!(f, "{} doubling", length(doubling)),
            Kind::Function(function) => f.write_str(&function.name),
        }
    }
}

/// A designer's timing function: its name, the parameters it asks for, and
/// the function. Made by [`Timing::function`].
///
/// Two are equal when they have the same name: the name is what the
/// definition and the drawing carry, and a net holds one function under a
/// name.
#[derive(Clone)]
pub struct TimingFunction {
    name: String,
    asks: Vec<String>,
    /// What each argument of the function is, beside `asks`.
    pub(crate) handed: Vec<Handed>,
    /// The type of the function itself: what tells two functions under one
    /// name apart, which a build refuses.
    pub(crate) function: TypeId,
    /// Whether the function captures nothing, so that its type is all of it.
    captures_nothing: bool,
    call: Call,
}

/// A designer's function as it is called: handed the start alone, a
/// timing's, or the number of the try too, a wait's alone.
#[derive(Clone)]
enum Call {
    Start(Arc<ErasedTimingFn>),
    Try(Arc<ErasedWaitFn>),
}

impl TimingFunction {
    /// Its name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The parameters it asks for, by name, in the order of the function's
    /// arguments after the start.
    pub fn asks(&self) -> &[String] {
        &self.asks
    }

    /// Which function it is: two given one function that ask for the same
    /// parameters answer the same for one start.
    pub(crate) fn id(&self) -> FunctionId {
        match &self.call {
            Call::Start(call) => FunctionId::of(self.function, self.captures_nothing, call),
            Call::Try(call) => FunctionId::of(self.function, self.captures_nothing, call),
        }
    }

    /// Whether it is handed the number of the try: a
    /// [`wait_function`](Timing::wait_function), which is a wait between
    /// tries alone.
    pub fn takes_try_number(&self) -> bool {
        matches!(self.call, Call::Try(_))
    }

    /// Asks it for the due instant of `start`, handed the parameters it
    /// names, and the number of the try for a wait's, which answers none
    /// without one. The build checked that the net has each at its type.
    fn ask(
        &self,
        start: SystemTime,
        try_number: Option<u32>,
        params: &[ParamSlot],
    ) -> Option<SystemTime> {
        let inputs: Vec<GuardInput<'_>> = self
            .asks
            .iter()
            .map(|name| {
                GuardInput::One(
                    &*param_slot(params, name)
                        .expect("the build checked the net has the parameter")
                        .value,
                )
            })
            .collect();
        match &self.call {
            Call::Start(call) => call(start, &inputs),
            Call::Try(call) => call(start, try_number?, &inputs),
        }
    }
}

impl PartialEq for TimingFunction {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
    }
}

impl Eq for TimingFunction {}

impl fmt::Debug for TimingFunction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TimingFunction")
            .field("name", &self.name)
            .field("asks", &self.asks)
            .finish_non_exhaustive()
    }
}

/// A function that can be a designer's timing asking for the parameters
/// `Names`: `Fn` of the start, a [`SystemTime`], then one `&T` per name,
/// returning `Option<SystemTime>`. `Args` is the tuple of the parameters'
/// types, inferred and never written.
///
/// Implemented for every such `Fn` of 0 to 16 parameters that is `Send +
/// Sync + 'static`, with a tuple of as many names, each `Into<String>`;
/// sealed. `Fn` and not `FnMut`: a timing keeps nothing between calls.
#[diagnostic::on_unimplemented(
    message = "this timing does not take the start and one argument for each name it asks for",
    label = "a timing of the names `{Names}`",
    note = "a timing takes the start, then one argument per parameter it names: \
            `Timing::function(\"later\", (\"wait\",), |start: SystemTime, wait: &Duration| \
            start.checked_add(*wait))`, and `()` for none",
    note = "a timing must be `Fn` and `Send + Sync + 'static`, its arguments annotated, and \
            return `Option<SystemTime>`"
)]
pub trait TimingFn<Names, Args>: TimingFnSealed<Names, Args> {}

macro_rules! impl_timing {
    ($(($t:ident, $r:ident, $i:tt)),*) => {
        impl<F, $($t, $r,)*> TimingFnSealed<($($r,)*), ($($t,)*)> for F
        where
            $($t: GuardArg, $r: Into<String>,)*
            F: Fn(SystemTime, $($t),*) -> Option<SystemTime>
                + for<'v> Fn(SystemTime, $(<$t as GuardArg>::Of<'v>),*) -> Option<SystemTime>
                + Send
                + Sync
                + 'static,
        {
            #[allow(
                non_snake_case,
                unused_variables,
                clippy::unused_unit,
                clippy::too_many_arguments
            )]
            fn erase(self, names: ($($r,)*)) -> ErasedTiming {
                fn call<$($t,)*>(
                    f: &impl Fn(SystemTime, $($t),*) -> Option<SystemTime>,
                    start: SystemTime,
                    $($t: $t),*
                ) -> Option<SystemTime> {
                    f(start, $($t),*)
                }
                ErasedTiming {
                    asks: vec![$(names.$i.into()),*],
                    handed: vec![$(<$t as GuardArg>::handed()),*],
                    call: Arc::new(move |start: SystemTime, inputs: &[GuardInput<'_>]| {
                        let gathered = ($(<$t as GuardArg>::gather(&inputs[$i]),)*);
                        call(&self, start, $(<$t as GuardArg>::view(&gathered.$i)),*)
                    }),
                }
            }
        }

        impl<F, $($t, $r,)*> TimingFn<($($r,)*), ($($t,)*)> for F
        where
            $($t: GuardArg, $r: Into<String>,)*
            F: Fn(SystemTime, $($t),*) -> Option<SystemTime>
                + for<'v> Fn(SystemTime, $(<$t as GuardArg>::Of<'v>),*) -> Option<SystemTime>
                + Send
                + Sync
                + 'static,
        {
        }
    };
}

for_each_arity!(impl_timing);

/// A function that can be a designer's wait between tries asking for the
/// parameters `Names`: `Fn` of the start, a [`SystemTime`], and the number
/// of the try that failed, a `u32`, then one `&T` per name, returning
/// `Option<SystemTime>`. `Args` is the tuple of the parameters' types,
/// inferred and never written.
///
/// Implemented for every such `Fn` of 0 to 16 parameters that is `Send +
/// Sync + 'static`, with a tuple of as many names, each `Into<String>`;
/// sealed.
#[diagnostic::on_unimplemented(
    message = "this wait does not take the start, the number of the try and one argument for \
               each name it asks for",
    label = "a wait of the names `{Names}`",
    note = "a wait takes the start and the number of the try, then one argument per parameter \
            it names: `Timing::wait_function(\"later\", (), |start: SystemTime, try_number: u32| \
            start.checked_add(Duration::from_secs(u64::from(try_number))))`, and `()` for none",
    note = "a wait must be `Fn` and `Send + Sync + 'static`, its arguments annotated, and \
            return `Option<SystemTime>`"
)]
pub trait WaitFn<Names, Args>: WaitFnSealed<Names, Args> {}

macro_rules! impl_wait {
    ($(($t:ident, $r:ident, $i:tt)),*) => {
        impl<F, $($t, $r,)*> WaitFnSealed<($($r,)*), ($($t,)*)> for F
        where
            $($t: GuardArg, $r: Into<String>,)*
            F: Fn(SystemTime, u32, $($t),*) -> Option<SystemTime>
                + for<'v> Fn(SystemTime, u32, $(<$t as GuardArg>::Of<'v>),*) -> Option<SystemTime>
                + Send
                + Sync
                + 'static,
        {
            #[allow(
                non_snake_case,
                unused_variables,
                clippy::unused_unit,
                clippy::too_many_arguments
            )]
            fn erase(self, names: ($($r,)*)) -> ErasedWait {
                fn call<$($t,)*>(
                    f: &impl Fn(SystemTime, u32, $($t),*) -> Option<SystemTime>,
                    start: SystemTime,
                    try_number: u32,
                    $($t: $t),*
                ) -> Option<SystemTime> {
                    f(start, try_number, $($t),*)
                }
                ErasedWait {
                    asks: vec![$(names.$i.into()),*],
                    handed: vec![$(<$t as GuardArg>::handed()),*],
                    call: Arc::new(move |start: SystemTime, try_number: u32, inputs: &[GuardInput<'_>]| {
                        let gathered = ($(<$t as GuardArg>::gather(&inputs[$i]),)*);
                        call(&self, start, try_number, $(<$t as GuardArg>::view(&gathered.$i)),*)
                    }),
                }
            }
        }

        impl<F, $($t, $r,)*> WaitFn<($($r,)*), ($($t,)*)> for F
        where
            $($t: GuardArg, $r: Into<String>,)*
            F: Fn(SystemTime, u32, $($t),*) -> Option<SystemTime>
                + for<'v> Fn(SystemTime, u32, $(<$t as GuardArg>::Of<'v>),*) -> Option<SystemTime>
                + Send
                + Sync
                + 'static,
        {
        }
    };
}

for_each_arity!(impl_wait);

/// Why a timing is refused as the net is built
/// ([`BuildError::TimingRefused`](crate::BuildError::TimingRefused)).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum TimingRefusal {
    /// `every` with a length of 0, which lays no grid.
    #[error("`every` has a length of 0, and its length is more than 0")]
    ZeroLength,
    /// `doubling` with a length of 0, which would never wait.
    #[error("`doubling` has a length of 0, and its length is more than 0")]
    DoublingFromZero,
    /// A wait between tries alone, `doubling` or a designer's function
    /// handed the number of the try, given as a transition's timing or
    /// net-time deadline.
    #[error("{timing:?} is a wait between tries alone, and no timing or net-time deadline")]
    WaitAlone {
        /// The timing, as a drawing writes it.
        timing: String,
    },
    /// A designer's timing function handed no number of the try, given as
    /// a wait between tries.
    #[error(
        "the timing function {name:?} is handed no number of the try: a wait between tries is a \
         standard timing, `doubling`, or a function made by `Timing::wait_function`"
    )]
    NotAWait {
        /// The function's name.
        name: String,
    },
    /// `daily_at` with a time that is not `HH:MM` or `HH:MM:SS`.
    #[error("{text:?} is not a time of day, `HH:MM` or `HH:MM:SS`")]
    TimeOfDay {
        /// The text given.
        text: String,
    },
    /// `daily_at` with an offset that is not `+HH:MM` or `-HH:MM`.
    #[error("{text:?} is not an offset from UTC, `+HH:MM` or `-HH:MM`")]
    UtcOffset {
        /// The text given.
        text: String,
    },
    /// An argument names a parameter the net does not have.
    #[error("it reads the parameter {name:?}, which the net does not have")]
    NoSuchParameter {
        /// The parameter's name.
        name: String,
    },
    /// An argument names a parameter of another type than it reads.
    #[error("it reads the parameter {name:?} as a {wants}, and the net's is a {has}")]
    ParameterType {
        /// The parameter's name.
        name: String,
        /// The type the argument reads.
        wants: &'static str,
        /// The parameter's type.
        has: &'static str,
    },
    /// A designer's timing function asks for what the net's parameters
    /// cannot hand it.
    #[error(transparent)]
    Function(crate::error::FunctionRefusal),
}

// ----- the arithmetic ------------------------------------------------------------

const NANOS_PER_SECOND: i128 = 1_000_000_000;
const NANOS_PER_DAY: i128 = 86_400 * NANOS_PER_SECOND;

/// `time` as nanoseconds since 1970-01-01T00:00:00Z, before it negative.
fn nanos(time: SystemTime) -> i128 {
    match time.duration_since(SystemTime::UNIX_EPOCH) {
        Ok(after) => i128::try_from(after.as_nanos()).unwrap_or(i128::MAX),
        Err(before) => -i128::try_from(before.duration().as_nanos()).unwrap_or(i128::MAX),
    }
}

/// The instant `nanos` nanoseconds from 1970-01-01T00:00:00Z, if the clock
/// holds it.
fn instant(nanos: i128) -> Option<SystemTime> {
    let length = |nanos: i128| -> Option<Duration> {
        let seconds = u64::try_from(nanos / NANOS_PER_SECOND).ok()?;
        let rest = u32::try_from(nanos % NANOS_PER_SECOND).ok()?;
        Some(Duration::new(seconds, rest))
    };
    if nanos >= 0 {
        SystemTime::UNIX_EPOCH.checked_add(length(nanos)?)
    } else {
        SystemTime::UNIX_EPOCH.checked_sub(length(-nanos)?)
    }
}

/// The first instant strictly after `start` a whole number of `length`s
/// from `anchor`. `None` for a length of 0.
fn next_on_grid(start: SystemTime, length: Duration, anchor: SystemTime) -> Option<SystemTime> {
    let length = i128::try_from(length.as_nanos()).ok()?;
    if length == 0 {
        return None;
    }
    let anchor = nanos(anchor);
    let steps = (nanos(start) - anchor).div_euclid(length) + 1;
    instant(anchor.checked_add(steps.checked_mul(length)?)?)
}

/// The first instant strictly after `start` at which the time of day at
/// `offset` nanoseconds from UTC is `time` nanoseconds past midnight.
fn next_at_time_of_day(start: SystemTime, time: i128, offset: i128) -> Option<SystemTime> {
    let local = nanos(start) + offset;
    let mut due = local.div_euclid(NANOS_PER_DAY) * NANOS_PER_DAY + time;
    if due <= local {
        due += NANOS_PER_DAY;
    }
    instant(due - offset)
}

/// Two digits, read as a number no more than `most`.
fn two_digits(text: &str, most: i128) -> Option<i128> {
    let bytes = text.as_bytes();
    if bytes.len() != 2 || !bytes.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let number = i128::from(bytes[0] - b'0') * 10 + i128::from(bytes[1] - b'0');
    (number <= most).then_some(number)
}

/// `HH:MM` or `HH:MM:SS` as nanoseconds past midnight.
fn time_of_day(text: &str) -> Option<i128> {
    let parts: Vec<&str> = text.split(':').collect();
    let (hours, minutes, seconds) = match parts[..] {
        [hours, minutes] => (hours, minutes, "00"),
        [hours, minutes, seconds] => (hours, minutes, seconds),
        _ => return None,
    };
    let seconds =
        two_digits(hours, 23)? * 3_600 + two_digits(minutes, 59)? * 60 + two_digits(seconds, 59)?;
    Some(seconds * NANOS_PER_SECOND)
}

/// `+HH:MM` or `-HH:MM` as nanoseconds east of UTC.
fn utc_offset_of(text: &str) -> Option<i128> {
    let sign = match text.as_bytes().first()? {
        b'+' => 1,
        b'-' => -1,
        _ => return None,
    };
    let (hours, minutes) = text[1..].split_once(':')?;
    let seconds = two_digits(hours, 23)? * 3_600 + two_digits(minutes, 59)? * 60;
    Some(sign * seconds * NANOS_PER_SECOND)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2027-01-15T00:00:00Z.
    fn midnight() -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(1_799_971_200)
    }

    fn at(seconds: u64) -> SystemTime {
        midnight() + Duration::from_secs(seconds)
    }

    fn secs(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    fn due(timing: impl Into<Timing>, start: SystemTime) -> Option<SystemTime> {
        timing.into().due(start, &[])
    }

    #[test]
    fn after_is_the_start_plus_the_length() {
        assert_eq!(due(Timing::after(secs(30)), at(5)), Some(at(35)));
        assert_eq!(due(Timing::after(Duration::ZERO), at(5)), Some(at(5)));
        assert_eq!(
            due(Timing::after(Duration::MAX), at(5)),
            None,
            "past the clock"
        );
    }

    #[test]
    fn every_is_the_next_point_strictly_after_the_start() {
        assert_eq!(
            due(Timing::every(secs(10)), at(0)),
            Some(at(10)),
            "on the grid"
        );
        assert_eq!(due(Timing::every(secs(10)), at(3)), Some(at(10)));
        assert_eq!(due(Timing::every(secs(10)), at(10)), Some(at(20)));
        let anchored = || Timing::every(secs(60)).anchor(at(7));
        assert_eq!(due(anchored(), at(0)), Some(at(7)), "before the anchor");
        assert_eq!(due(anchored(), at(7)), Some(at(67)));
        assert_eq!(due(anchored(), at(100)), Some(at(127)));
        let before_1970 = SystemTime::UNIX_EPOCH - secs(25);
        assert_eq!(
            due(Timing::every(secs(10)).anchor(before_1970), at(0)),
            Some(at(5))
        );
        assert_eq!(due(Timing::every(Duration::ZERO), at(0)), None);
    }

    #[test]
    fn a_due_instant_is_taken_up_to_the_millisecond() {
        let start = at(0);
        assert_eq!(
            due(Timing::after(Duration::from_nanos(1)), start),
            Some(start + Duration::from_millis(1))
        );
        assert_eq!(
            due(Timing::every(Duration::from_micros(1_500)), start),
            Some(start + Duration::from_millis(2)),
            "1.5 ms is taken up to 2"
        );
    }

    #[test]
    fn daily_at_is_the_next_time_of_day_at_its_offset() {
        let eight = |offset: &str| Timing::daily_at("08:00", offset);
        assert_eq!(due(eight("+00:00"), at(0)), Some(at(8 * 3_600)));
        assert_eq!(due(eight("+01:00"), at(0)), Some(at(7 * 3_600)));
        assert_eq!(due(eight("-05:30"), at(0)), Some(at(13 * 3_600 + 1_800)));
        assert_eq!(
            due(eight("+00:00"), at(8 * 3_600)),
            Some(at(32 * 3_600)),
            "strictly after: the next day"
        );
        assert_eq!(
            due(eight("+09:00"), at(0)),
            Some(at(23 * 3_600)),
            "08:00 at +09:00 is 23:00 UTC the day before; the next is tonight"
        );
        assert_eq!(
            due(Timing::daily_at("23:59:30", "+00:00"), at(86_399)),
            Some(at(86_400 + 86_370))
        );
    }

    #[test]
    fn the_texts_of_daily_at_are_read_by_hand() {
        assert_eq!(time_of_day("08:00"), Some(8 * 3_600 * NANOS_PER_SECOND));
        assert_eq!(time_of_day("23:59:59"), Some(86_399 * NANOS_PER_SECOND));
        for bad in [
            "8:00",
            "24:00",
            "08:60",
            "08:00:60",
            "08",
            "08:00:00:00",
            "ab:cd",
            "",
        ] {
            assert_eq!(time_of_day(bad), None, "{bad:?}");
        }
        assert_eq!(utc_offset_of("+01:00"), Some(3_600 * NANOS_PER_SECOND));
        assert_eq!(utc_offset_of("-05:30"), Some(-19_800 * NANOS_PER_SECOND));
        for bad in [
            "01:00", "+1:00", "+24:00", "+01:60", "+0100", "Z", "UTC", "",
        ] {
            assert_eq!(utc_offset_of(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn an_answer_before_the_start_is_the_start() {
        let early = Timing::function("early", (), |start: SystemTime| {
            start.checked_sub(Duration::from_secs(5))
        });
        assert_eq!(due(early, at(5)), Some(at(5)));
        let none = Timing::function("never", (), |_: SystemTime| None);
        assert_eq!(due(none, at(5)), None, "a function that answers none fails");
    }

    #[test]
    fn a_fixed_argument_is_checked_as_declared() {
        assert_eq!(
            Timing::from(Timing::every(Duration::ZERO)).check(&[]),
            [TimingRefusal::ZeroLength]
        );
        assert_eq!(
            Timing::daily_at("8am", "+00:00").check(&[]),
            [TimingRefusal::TimeOfDay { text: "8am".into() }]
        );
        assert_eq!(
            Timing::daily_at("08:00", "CET").check(&[]),
            [TimingRefusal::UtcOffset { text: "CET".into() }]
        );
        assert_eq!(
            Timing::after(Parameter::named("wait")).check(&[]),
            [TimingRefusal::NoSuchParameter {
                name: "wait".into()
            }]
        );
    }

    /// A length is written in the largest of `d`, `h`, `min`, `s` and `ms`
    /// in which it is a whole number, zero in seconds, and one that is no
    /// whole number of milliseconds in milliseconds with their fraction.
    #[test]
    fn a_length_is_written_in_the_largest_unit_it_is_whole_in() {
        let cases = [
            (secs(2 * 86_400), "2d"),
            (secs(2 * 3_600), "2h"),
            (secs(25 * 3_600), "25h"),
            (secs(300), "5min"),
            (secs(90), "90s"),
            (secs(1), "1s"),
            (Duration::from_millis(1_500), "1500ms"),
            (Duration::from_millis(250), "250ms"),
            (Duration::from_micros(500), "0.5ms"),
            (Duration::from_micros(1_500), "1.5ms"),
            (Duration::from_nanos(1_000_250), "1.00025ms"),
            (Duration::ZERO, "0s"),
        ];
        for (length, words) in cases {
            assert_eq!(Timing::length_words(length), words, "{length:?}");
        }
    }

    /// A wait between tries is handed the start and the number of the try
    /// that failed: `doubling` waits its length times 2 to the power `n - 1`
    /// after try `n`, with no bound but the clock's, and fails from a length
    /// of 0; the standard timings ignore the number; a designer's wait is
    /// handed it; a wait alone answers none as a timing.
    #[test]
    fn a_wait_is_handed_the_number_of_the_try() {
        let wait = |timing: &Timing, n: u32| timing.next_try_due(at(5), n, &[]);
        let doubling = Timing::doubling(secs(1));
        assert_eq!(wait(&doubling, 1), Some(at(6)));
        assert_eq!(wait(&doubling, 2), Some(at(7)));
        assert_eq!(wait(&doubling, 3), Some(at(9)));
        assert_eq!(wait(&doubling, 11), Some(at(5 + 1024)));
        assert_eq!(wait(&doubling, 38), Some(at(5 + (1 << 37))));
        assert_eq!(wait(&doubling, 39), None, "after the last a clock keeps");
        let from_a_nanosecond = Timing::doubling(Duration::from_nanos(1));
        assert_eq!(
            wait(&from_a_nanosecond, 41),
            Some(at(5) + Duration::from_millis(1_099_512))
        );
        assert_eq!(wait(&from_a_nanosecond, u32::MAX), None);
        let longest = Timing::doubling(Duration::MAX);
        assert_eq!((wait(&longest, 1), wait(&longest, 200)), (None, None));
        assert_eq!(wait(&doubling, 0), None, "there is no try 0");
        assert_eq!(wait(&Timing::doubling(Duration::ZERO), 1), None);
        assert_eq!(wait(&Timing::after(secs(30)), 4), Some(at(35)));
        let by_try = Timing::wait_function("a second a try", (), |start: SystemTime, n: u32| {
            start.checked_add(secs(u64::from(n)))
        });
        assert!(by_try.is_wait_alone() && doubling.is_wait_alone());
        assert!(!Timing::after(secs(1)).is_wait_alone());
        assert_eq!(wait(&by_try, 3), Some(at(8)));
        assert_eq!(by_try.due(at(5), &[]), None, "no timing");
        assert_eq!(doubling.due(at(5), &[]), None, "no timing");
        assert_eq!(
            Timing::doubling(Duration::ZERO).check(&[]),
            [TimingRefusal::DoublingFromZero]
        );
    }

    /// A wait is drawn after the number of tries: `at once` for a wait of
    /// 0, `waits` and a length or a parameter, `waits 1s doubling`, `waits
    /// until` and a schedule, `waits` and a designer's function by its name.
    #[test]
    fn a_wait_is_drawn_in_words_of_its_own() {
        assert_eq!(Timing::after(Duration::ZERO).wait_words(), "at once");
        assert_eq!(Timing::after(secs(30)).wait_words(), "waits 30s");
        assert_eq!(
            Timing::after(Parameter::named("pause")).wait_words(),
            "waits <pause>"
        );
        assert_eq!(Timing::doubling(secs(1)).wait_words(), "waits 1s doubling");
        assert_eq!(Timing::doubling(secs(1)).to_string(), "1s doubling");
        assert_eq!(
            Timing::from(Timing::every(secs(300))).wait_words(),
            "waits until every 5min"
        );
        assert_eq!(
            Timing::daily_at("08:00", "+01:00").wait_words(),
            "waits until daily at 08:00 +01:00"
        );
        let named = Timing::wait_function("backoff", (), |start: SystemTime, _: u32| Some(start));
        assert_eq!(named.wait_words(), "waits backoff");
    }

    #[test]
    fn a_timing_is_drawn_as_one_row() {
        assert_eq!(Timing::after(secs(30)).to_string(), "after 30s");
        assert_eq!(
            Timing::from(Timing::every(secs(300))).to_string(),
            "every 5min"
        );
        assert_eq!(
            Timing::from(Timing::every(Duration::from_millis(1_500)).anchor(at(7))).to_string(),
            "every 1500ms from 2027-01-15T00:00:07.000Z"
        );
        assert_eq!(
            Timing::after(Duration::from_secs(90)).to_string(),
            "after 90s"
        );
        assert_eq!(
            Timing::daily_at("08:00", "+01:00").to_string(),
            "daily at 08:00 +01:00"
        );
        assert_eq!(
            Timing::after(Parameter::named("wait")).to_string(),
            "after <wait>"
        );
        assert_eq!(
            Timing::from(
                Timing::every(Parameter::named("period")).anchor(Parameter::named("from"))
            )
            .to_string(),
            "every <period> from <from>"
        );
    }
}
