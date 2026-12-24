//! Priority and the selector: which of a net's transitions may launch, and
//! which one does.
//!
//! A transition's [`Priority`] is a finite number, 0 unless it declares
//! another, or a designer's function of the tokens its transition's arcs
//! offer and the net's parameters it asks for, never the net
//! ([`Priority::function`]). It holds lower transitions back, the
//! literature's meaning: a transition is **firable** when it is enabled and
//! no transition of higher priority in its own net is firable or has a
//! firing in flight ([`TransitionStatus::firable`](crate::TransitionStatus::firable)). It is
//! asked of the binding a launch would take, the oldest; of a transition
//! that waits for a free token, of the oldest binding counting the tokens in
//! use, the one that makes it enabled. A transition with no binding has no
//! priority and holds nothing back, and a firing keeps the priority worked
//! out at its launch, which holds lower transitions back while it is in
//! flight. So a named [`fire`](crate::Net::fire) of a transition that is
//! enabled and not firable is refused ([`Outranked`](crate::Outranked)).
//!
//! What a priority function is handed for each name is what a
//! [guard](crate::guard) is handed, and checked when the net is built
//! ([`BuildError::PriorityRefused`](crate::BuildError::PriorityRefused)). It
//! answers a finite number: a `NaN` or an infinity is an error before
//! launch ([`SelectionFault::NanPriority`](crate::SelectionFault::NanPriority),
//! [`SelectionFault::InfinitePriority`](crate::SelectionFault::InfinitePriority)),
//! and a declared number that is not finite is refused at build
//! ([`BuildError::InvalidPriority`](crate::BuildError::InvalidPriority)).
//!
//! A net has one [`Selector`], its own, given when it is built
//! ([`NetBuilder::selector`](crate::NetBuilder::selector)). It is handed the
//! transitions that are firable and can launch now, which share one
//! priority, by id and name, in declared order ([`Offered`]), and the net's
//! parameters it asks for; no places, no tokens and not their priority. It
//! answers one of them. One that declines, or answers what it was not
//! offered, is an error before launch
//! ([`SelectionFailed`](crate::SelectionFailed)). A net without one takes
//! the first offered by its [`TieBreak`](crate::TieBreak).
//!
//! A priority function and a selector give the same answer for the same
//! inputs, and how often they are asked is not promised. Each has a name,
//! which the wire and a drawing show of it, and one name stands for one
//! function in a net, guards, filters, priorities and the selector together
//! ([`BuildError::DuplicateFunctionName`](crate::BuildError::DuplicateFunctionName)).
//! A panic in either goes on to the caller of whatever asked it.
//!
//! ```
//! use petritype::priority::{Offered, Priority, Selector};
//! use petritype::{Launch, Lent, NetBuilder, TakeArc};
//!
//! #[derive(Debug, Clone)]
//! struct Order { rush: bool }
//!
//! let mut b = NetBuilder::new();
//! let orders = b.place::<Order>("Orders");
//! let served = b.place::<Order>("Served");
//! let notes = b.place::<u32>("Notes");
//! b.param("rush_bonus", 10.0_f64);
//! b.seed(orders, [Order { rush: false }]);
//! b.seed(notes, [1]);
//! let serve = b
//!     .transition("Serve", (TakeArc::new(orders).named("order"),), (served.named("served").passing_on("order"),), |o: Lent<Order>| (o.pass_on(),))
//!     .priority(Priority::function("urgency", ("order", "rush_bonus"), |order: &Order, bonus: &f64| {
//!         if order.rush { 1.0 + bonus } else { 1.0 }
//!     }))
//!     .id();
//! let file = b
//!     .transition("File", (TakeArc::new(notes).named("note"),), (), |_: Lent<u32>| ())
//!     .id();
//! b.selector(Selector::function("last", (), |offered: &[Offered]| offered.last().map(|o| o.transition)));
//! let mut net = b.build()?;
//!
//! assert_eq!(net.priority_of(serve)?, Some(1.0));
//! assert_eq!(net.firable()?, [serve], "File, at 0, is held back");
//! // Each waited for: Serve in flight would hold File back.
//! let firing = net.fire_with(None, Launch::WAIT)?.expect("Serve is firable");
//! assert_eq!(firing.transition(), serve);
//! let firing = net.fire_with(None, Launch::WAIT)?.expect("File is firable now");
//! assert_eq!(firing.transition(), file);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

use std::any::TypeId;
use std::fmt;
use std::sync::Arc;

use crate::arity::for_each_arity;
use crate::filter::FunctionId;
use crate::ids::TransitionId;
use crate::sealed::{
    ErasedPriority, ErasedPriorityFn, ErasedSelector, ErasedSelectorFn, GuardArg, GuardInput,
    Handed, PriorityFnSealed, SelectorFnSealed,
};

// ----- priority ---------------------------------------------------------------

/// A transition's priority, given with
/// [`TransitionBuilder::priority`](crate::TransitionBuilder::priority): a
/// finite number, or a designer's function. See the [module](crate::priority).
///
/// A number converts into one, so `.priority(5.0)` declares the number 5.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Priority {
    info: PriorityInfo,
}

impl Priority {
    /// A number: the priority of every binding of the transition. Finite,
    /// or the build refuses it
    /// ([`BuildError::InvalidPriority`](crate::BuildError::InvalidPriority)).
    pub fn number(priority: f64) -> Priority {
        Priority {
            info: PriorityInfo::Number(priority),
        }
    }

    /// A designer's priority: `f`, named `name`, handed what `asks` names,
    /// in that order, by reference, as a [guard](crate::Guard::function) is,
    /// and answering a finite number.
    ///
    /// `asks` is a tuple of names, each an input arc of the transition or a
    /// parameter of the net, `("order", "rush_bonus")`, and `("order",)`
    /// for one; `f` takes one argument per name, in the same order: `&T`
    /// for an arc of one token and for a parameter, `&[&T]` for an arc of a
    /// count or of all, oldest first. A function that asks for nothing is
    /// refused: it is a number. What each argument's type must be is
    /// checked when the net is built.
    pub fn function<Names, Args, F>(name: impl Into<String>, asks: Names, f: F) -> Priority
    where
        F: PriorityFn<Names, Args> + 'static,
    {
        let ErasedPriority { asks, handed, call } = PriorityFnSealed::erase(f, asks);
        Priority {
            info: PriorityInfo::Function(PriorityFunction {
                name: name.into(),
                asks,
                handed,
                function: TypeId::of::<F>(),
                captures_nothing: size_of::<F>() == 0,
                call,
            }),
        }
    }

    /// What this priority is, as the read API, the wire and a drawing see
    /// it.
    pub fn info(&self) -> &PriorityInfo {
        &self.info
    }

    /// The priority as the net keeps it.
    pub(crate) fn into_info(self) -> PriorityInfo {
        self.info
    }
}

impl From<f64> for Priority {
    fn from(priority: f64) -> Priority {
        Priority::number(priority)
    }
}

/// A priority as a transition keeps it and a reader sees it:
/// [`TransitionInfo::priority`](crate::TransitionInfo::priority).
///
/// With the `serde` feature it is `Serialize` in the protocol's shape: a
/// number, or a function's name as a string.
///
/// Two are equal when they are the same number, `NaN` equal to itself,
/// or functions of the same name.
///
/// `#[non_exhaustive]`: match with a `_` arm.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum PriorityInfo {
    /// A number, [`Priority::number`]: 0 for a transition that declares
    /// none.
    Number(f64),
    /// A designer's function, [`Priority::function`].
    Function(PriorityFunction),
}

impl PartialEq for PriorityInfo {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (PriorityInfo::Number(a), PriorityInfo::Number(b)) => {
                a == b || (a.is_nan() && b.is_nan())
            }
            (PriorityInfo::Function(a), PriorityInfo::Function(b)) => a == b,
            _ => false,
        }
    }
}

impl Eq for PriorityInfo {}

impl Default for PriorityInfo {
    fn default() -> PriorityInfo {
        PriorityInfo::Number(0.0)
    }
}

impl PriorityInfo {
    /// The number, for a priority that is one.
    pub fn number(&self) -> Option<f64> {
        match self {
            PriorityInfo::Number(number) => Some(*number),
            PriorityInfo::Function(_) => None,
        }
    }

    /// The function, for a priority that is one.
    pub fn function(&self) -> Option<&PriorityFunction> {
        match self {
            PriorityInfo::Number(_) => None,
            PriorityInfo::Function(function) => Some(function),
        }
    }

    /// Whether it is the number 0, what a transition that declares none
    /// has, which a drawing leaves out.
    pub fn is_default(&self) -> bool {
        self.number() == Some(0.0)
    }
}

#[cfg(feature = "serde")]
impl serde::Serialize for PriorityInfo {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            PriorityInfo::Number(number) => serializer.serialize_f64(*number),
            PriorityInfo::Function(function) => serializer.serialize_str(function.name()),
        }
    }
}

/// A designer's priority: its name, what it asks for and the function.
/// Made by [`Priority::function`].
///
/// Two are equal when they have the same name: the name is what the
/// definition and the wire carry, and a net holds one function under a
/// name.
#[derive(Clone)]
pub struct PriorityFunction {
    name: String,
    /// The names it asks for, in the order of the function's arguments.
    asks: Vec<String>,
    /// What each argument of the function is, beside `asks`.
    pub(crate) handed: Vec<Handed>,
    /// The type of the function itself: what tells two functions under one
    /// name apart, which a build refuses.
    pub(crate) function: TypeId,
    /// Whether the function captures nothing, so that its type alone says
    /// which function it is.
    captures_nothing: bool,
    call: Arc<ErasedPriorityFn>,
}

impl PriorityFunction {
    /// Its name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The input arcs and parameters it asks for, by name, in the order of
    /// the function's arguments.
    pub fn asks(&self) -> &[String] {
        &self.asks
    }

    /// Which function it is.
    pub(crate) fn id(&self) -> FunctionId {
        FunctionId::of(self.function, self.captures_nothing, &self.call)
    }

    /// Asks it of these inputs, one per name it asks for, in that order.
    pub(crate) fn ask(&self, inputs: &[GuardInput<'_>]) -> f64 {
        (self.call)(inputs)
    }
}

impl PartialEq for PriorityFunction {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
    }
}

impl Eq for PriorityFunction {}

impl fmt::Debug for PriorityFunction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PriorityFunction")
            .field("name", &self.name)
            .field("asks", &self.asks)
            .finish_non_exhaustive()
    }
}

/// A function that can be a designer's priority asking for the names
/// `Names`: `Fn` of one argument per name, each `&T` or `&[&T]`, as a
/// [guard](crate::guard)'s, returning `f64`. `Args` is the tuple of its
/// argument types, inferred and never written.
///
/// Implemented for every such `Fn` of arity 0 to 16 that is `Send + Sync +
/// 'static`, with a tuple of as many names, each `Into<String>`; sealed.
#[diagnostic::on_unimplemented(
    message = "this priority does not take one argument for each name it asks for",
    label = "a priority of the names `{Names}`",
    note = "a priority names what it asks for and takes one argument per name, in the same \
            order: `Priority::function(\"urgency\", (\"order\",), |order: &Order| ..)`",
    note = "a priority must be `Fn` and `Send + Sync + 'static`, its arguments annotated, and \
            return `f64`"
)]
pub trait PriorityFn<Names, Args>: PriorityFnSealed<Names, Args> {}

// As for a guard: each argument's type is read off the function as written,
// and the function is called through its form for every lifetime of what it
// is handed.
macro_rules! impl_priority {
    ($(($t:ident, $r:ident, $i:tt)),*) => {
        impl<F, $($t, $r,)*> PriorityFnSealed<($($r,)*), ($($t,)*)> for F
        where
            $($t: GuardArg, $r: Into<String>,)*
            F: Fn($($t),*) -> f64
                + for<'v> Fn($(<$t as GuardArg>::Of<'v>),*) -> f64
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
            fn erase(self, names: ($($r,)*)) -> ErasedPriority {
                fn call<$($t,)*>(f: &impl Fn($($t),*) -> f64, $($t: $t),*) -> f64 {
                    f($($t),*)
                }
                ErasedPriority {
                    asks: vec![$(names.$i.into()),*],
                    handed: vec![$(<$t as GuardArg>::handed()),*],
                    call: Arc::new(move |inputs: &[GuardInput<'_>]| {
                        let gathered = ($(<$t as GuardArg>::gather(&inputs[$i]),)*);
                        call(&self, $(<$t as GuardArg>::view(&gathered.$i)),*)
                    }),
                }
            }
        }

        impl<F, $($t, $r,)*> PriorityFn<($($r,)*), ($($t,)*)> for F
        where
            $($t: GuardArg, $r: Into<String>,)*
            F: Fn($($t),*) -> f64
                + for<'v> Fn($(<$t as GuardArg>::Of<'v>),*) -> f64
                + Send
                + Sync
                + 'static,
        {
        }
    };
}

for_each_arity!(impl_priority);

// ----- the selector -----------------------------------------------------------

/// One transition a [`Selector`] is offered: its id, which it answers
/// with, and its name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct Offered<'a> {
    /// The transition's id.
    pub transition: TransitionId,
    /// Its name, unique within the net.
    pub name: &'a str,
}

/// A net's selector, given with
/// [`NetBuilder::selector`](crate::NetBuilder::selector): a designer's
/// function that picks which of the transitions offered launches. See the
/// [module](crate::priority).
#[derive(Clone)]
pub struct Selector {
    name: String,
    asks: Vec<String>,
    pub(crate) handed: Vec<Handed>,
    pub(crate) function: TypeId,
    call: Arc<ErasedSelectorFn>,
}

impl Selector {
    /// A selector: `f`, named `name`, handed the transitions offered and
    /// then the parameters of the net `asks` names, in that order, each by
    /// reference, `&T`; `("season",)` for one, `()` for none. It answers
    /// the id of one of the transitions offered; `None`, or any other id,
    /// is an error before launch. What each argument's type must be is
    /// checked when the net is built
    /// ([`BuildError::SelectorRefused`](crate::BuildError::SelectorRefused)).
    pub fn function<Names, Args, F>(name: impl Into<String>, asks: Names, f: F) -> Selector
    where
        F: SelectorFn<Names, Args> + 'static,
    {
        let ErasedSelector { asks, handed, call } = SelectorFnSealed::erase(f, asks);
        Selector {
            name: name.into(),
            asks,
            handed,
            function: TypeId::of::<F>(),
            call,
        }
    }

    /// Its name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The parameters it asks for, by name, in the order of the function's
    /// arguments after the first.
    pub fn asks(&self) -> &[String] {
        &self.asks
    }

    /// The function it is, for the answers kept of it: a net has one
    /// selector.
    pub(crate) fn id(&self) -> FunctionId {
        FunctionId::Type(self.function)
    }

    /// Asks it to choose among `offered`, handed `inputs`, one per name it
    /// asks for.
    pub(crate) fn choose(
        &self,
        offered: &[Offered<'_>],
        inputs: &[GuardInput<'_>],
    ) -> Option<TransitionId> {
        (self.call)(offered, inputs)
    }
}

impl fmt::Debug for Selector {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Selector")
            .field("name", &self.name)
            .field("asks", &self.asks)
            .finish_non_exhaustive()
    }
}

/// A function that can be a net's selector asking for the parameters
/// `Names`: `Fn` of the transitions offered, `&[Offered]`, then one `&T` per
/// name, returning `Option<TransitionId>`. `Args` is the tuple of the
/// parameters' types, inferred and never written.
///
/// Implemented for every such `Fn` of 0 to 16 parameters that is `Send +
/// Sync + 'static`, with a tuple of as many names, each `Into<String>`;
/// sealed.
#[diagnostic::on_unimplemented(
    message = "this selector does not take the transitions offered and one argument for each \
               name it asks for",
    label = "a selector of the names `{Names}`",
    note = "a selector takes the transitions offered, then one argument per parameter it names: \
            `Selector::function(\"by_season\", (\"season\",), |offered: &[Offered], season: \
            &u32| ..)`, and `()` for none",
    note = "a selector must be `Fn` and `Send + Sync + 'static`, its arguments annotated, and \
            return `Option<TransitionId>`"
)]
pub trait SelectorFn<Names, Args>: SelectorFnSealed<Names, Args> {}

macro_rules! impl_selector {
    ($(($t:ident, $r:ident, $i:tt)),*) => {
        impl<F, $($t, $r,)*> SelectorFnSealed<($($r,)*), ($($t,)*)> for F
        where
            $($t: GuardArg, $r: Into<String>,)*
            F: for<'o> Fn(&'o [Offered<'o>], $($t),*) -> Option<TransitionId>
                + for<'v> Fn(&'v [Offered<'v>], $(<$t as GuardArg>::Of<'v>),*) -> Option<TransitionId>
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
            fn erase(self, names: ($($r,)*)) -> ErasedSelector {
                fn call<'o, $($t,)*>(
                    f: &impl Fn(&'o [Offered<'o>], $($t),*) -> Option<TransitionId>,
                    offered: &'o [Offered<'o>],
                    $($t: $t),*
                ) -> Option<TransitionId> {
                    f(offered, $($t),*)
                }
                ErasedSelector {
                    asks: vec![$(names.$i.into()),*],
                    handed: vec![$(<$t as GuardArg>::handed()),*],
                    call: Arc::new(move |offered: &[Offered<'_>], inputs: &[GuardInput<'_>]| {
                        let gathered = ($(<$t as GuardArg>::gather(&inputs[$i]),)*);
                        call(&self, offered, $(<$t as GuardArg>::view(&gathered.$i)),*)
                    }),
                }
            }
        }

        impl<F, $($t, $r,)*> SelectorFn<($($r,)*), ($($t,)*)> for F
        where
            $($t: GuardArg, $r: Into<String>,)*
            F: for<'o> Fn(&'o [Offered<'o>], $($t),*) -> Option<TransitionId>
                + for<'v> Fn(&'v [Offered<'v>], $(<$t as GuardArg>::Of<'v>),*) -> Option<TransitionId>
                + Send
                + Sync
                + 'static,
        {
        }
    };
}

for_each_arity!(impl_selector);
