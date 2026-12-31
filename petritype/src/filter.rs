//! Filters: which tokens an arc, a query or a connection keeps.
//!
//! A filter is a function of one token that says yes or no. Most are the
//! **standard filters**, which are data and need no token type, so a caller
//! with no registered code can send one over a wire:
//!
//! | function | accepts a token whose key |
//! |---|---|
//! | [`equal`](Filter::equal), [`not_equal`](Filter::not_equal) | is, or is not, a fixed value or a net parameter |
//! | [`less_than`](Filter::less_than), [`at_most`](Filter::at_most), [`greater_than`](Filter::greater_than), [`at_least`](Filter::at_least) | is ordered so against one |
//! | [`one_of`](Filter::one_of) | is one of a set of fixed values |
//! | [`absent`](Filter::absent), [`present`](Filter::present) | is missing, or there |
//!
//! One standard filter asks of no key:
//! [`nothing_in_flight_inside`](Filter::nothing_in_flight_inside) accepts a
//! token none of whose nets has a firing in flight, for an arc whose
//! transition waits for the work inside to end.
//!
//! A token of a place that holds nets has, beside the keys its place
//! declares, the key `quiescent`, which is the library's: true when every net
//! the token carries is quiescent, with no transition enabled and no firing
//! under way at any depth ([`Net::is_quiescent_deep`](crate::Net::is_quiescent_deep)),
//! and so for a token that carries none. In a [driven](crate::NetBuilder::autonomous)
//! place, the token's own or one deeper down, an enabled transition does not
//! count. A standard filter reads the key as any key that is true or false. So
//! an arc can take a token once the work inside it is done:
//!
//! ```
//! use petritype::{Filter, Lent, Net, NetBuilder, TakeArc};
//!
//! let mut b = NetBuilder::new();
//! let cars = b.place_nested::<Net>("Cars");
//! b.transition(
//!     "Crush",
//!     (TakeArc::new(cars).filter(Filter::equal("quiescent", true)).named("car"),),
//!     (),
//!     |_car: Lent<Net>| (),
//! );
//! b.build()?;
//! # Ok::<(), petritype::BuildError>(())
//! ```
//!
//! Such a token has the key `completed` too: true when every net it carries that
//! declares [completion criteria](crate::NetBuilder::completion_criterion) meets
//! them all ([`Net::completed`](crate::Net::completed)), false when one does not,
//! and absent when none declares any. Where a transition is not enabled because the
//! key is absent, its status names the token
//! ([`TransitionStatus::no_completion_criteria`](crate::TransitionStatus::no_completion_criteria)).
//!
//! The library works either key out as a filter, a query or a reader of the
//! net's state comes to the token. A state shows one at a place only where an
//! arc of the net filters on it ([`PlaceInfo::keys`](crate::PlaceInfo::keys)).
//! Where a guard, a filter or a binding function fails in a net the token
//! carries, the key is false, and the status of the transition whose filter
//! refused the token names the failure
//! ([`TransitionStatus::failure_inside`](crate::TransitionStatus::failure_inside)).
//!
//! [`all_of`](Filter::all_of) joins several filters, all of which must
//! accept. A **designer's filter** is a named function handed one token,
//! [`Filter::function`]; a **filter over all** the tokens of an arc whose
//! count is all is handed them and returns the ones to use, and is written
//! only on such an arc, [`ResetArc::filter_all`](crate::ResetArc::filter_all)
//! and [`SurveyArc::filter_all`](crate::SurveyArc::filter_all).
//!
//! A key that may be absent ([`KeyInfo::optional`](crate::KeyInfo::optional)) is equal to nothing and
//! has no order where a token lacks it: `equal` and `one_of` reject such a
//! token, `not_equal` accepts it, the four order comparisons reject it,
//! `absent` accepts it and `present` rejects it. A net parameter of an `Option`
//! of a key type is compared as the value it holds, and holding `None` it can be
//! compared with no key (`rules/arcs.md` 14): a net whose arc's filter reads it is
//! refused as it is built, as is a set or a load that would give it `None`, and a
//! query that names it is refused.
//!
//! ```
//! use petritype::{Filter, Lent, NetBuilder, Parameter, Query, TakeArc};
//!
//! #[derive(Debug, Clone)]
//! struct Parcel { weight: f64, zone: i64, courier: Option<String> }
//!
//! let mut b = NetBuilder::new();
//! let dock = b.place::<Parcel>("Dock");
//! let heavy = b.place::<Parcel>("Heavy");
//! b.key(dock, "weight", |p: &Parcel| p.weight);
//! b.key(dock, "zone", |p: &Parcel| p.zone);
//! b.key(dock, "courier", |p: &Parcel| p.courier.clone());
//! b.param("limit", 20.0);
//! b.seed(dock, [Parcel { weight: 25.0, zone: 7, courier: None }]);
//! b.transition(
//!     "Weigh",
//!     (TakeArc::new(dock)
//!         .filter(Filter::greater_than("weight", Parameter::named("limit")))
//!         .named("parcel"),),
//!     (heavy.named("heavy").passing_on("parcel"),),
//!     |p: Lent<Parcel>| (p.pass_on(),),
//! );
//! let net = b.build()?;
//!
//! let unclaimed = Query::from(Filter::absent("courier"));
//! assert_eq!(net.query(&unclaimed)?.len(), 1);
//! assert_eq!(net.query(&Query::from(Filter::one_of("zone", [7, 9])))?.len(), 1);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! What a filter asks is checked where it is used: on an arc when the net
//! is built ([`BuildError::FilterRefused`](crate::BuildError::FilterRefused)),
//! in a query when it is asked ([`NetError::FilterRefused`](crate::NetError::FilterRefused)),
//! with the same [`FilterRefusal`]s.

use std::any::{Any, TypeId, type_name};
use std::cmp::Ordering;
use std::fmt;
use std::sync::Arc;

use crate::error::FilterRefusal;
use crate::ids::PlaceId;
use crate::keys::{KeyKind, KeyValue, Keys, compare_whole};
use crate::nested::NestedVtable;
use crate::net_keys::{NetKey, Takes};
use crate::param::{ParamSlot, param_slot};
use crate::place::PlaceMeta;

// ----- the standard filters' parts ---------------------------------------------

/// How a standard filter compares a key with a value: the six comparisons,
/// by the names they have on the wire ([`name`](Comparison::name)).
///
/// `equal` and `not_equal` are refused on a key that is a number with a
/// fraction, which is compared by order only; the four order comparisons
/// are refused on a key that is true or false. Strings are ordered by code
/// point.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Comparison {
    /// `equal`: the key is the value.
    Equal,
    /// `not_equal`: the key is not the value, or either is missing.
    NotEqual,
    /// `less_than`.
    LessThan,
    /// `at_most`: less than or equal.
    AtMost,
    /// `greater_than`.
    GreaterThan,
    /// `at_least`: greater than or equal.
    AtLeast,
}

impl Comparison {
    /// Every comparison, in the order above.
    pub const ALL: [Comparison; 6] = [
        Comparison::Equal,
        Comparison::NotEqual,
        Comparison::LessThan,
        Comparison::AtMost,
        Comparison::GreaterThan,
        Comparison::AtLeast,
    ];

    /// The function's name on the wire: `"equal"`, `"not_equal"`,
    /// `"less_than"`, `"at_most"`, `"greater_than"` or `"at_least"`.
    pub fn name(self) -> &'static str {
        match self {
            Comparison::Equal => "equal",
            Comparison::NotEqual => "not_equal",
            Comparison::LessThan => "less_than",
            Comparison::AtMost => "at_most",
            Comparison::GreaterThan => "greater_than",
            Comparison::AtLeast => "at_least",
        }
    }

    /// The comparison of this name on the wire, if there is one.
    pub fn named(name: &str) -> Option<Comparison> {
        Comparison::ALL
            .into_iter()
            .find(|comparison| comparison.name() == name)
    }

    /// Whether it compares by order: the four that are not `equal` and
    /// `not_equal`.
    pub fn orders(self) -> bool {
        !matches!(self, Comparison::Equal | Comparison::NotEqual)
    }

    /// Whether a key that compares as `ordering` with the value passes.
    fn passes(self, ordering: Ordering) -> bool {
        match self {
            Comparison::Equal => ordering.is_eq(),
            Comparison::NotEqual => ordering.is_ne(),
            Comparison::LessThan => ordering.is_lt(),
            Comparison::AtMost => ordering.is_le(),
            Comparison::GreaterThan => ordering.is_gt(),
            Comparison::AtLeast => ordering.is_ge(),
        }
    }
}

/// What a standard filter compares a key with: a fixed value, or a net
/// parameter by its name ([`Parameter`]).
///
/// Made from a value by `From`, so a comparison takes `20.0`, `7`, `"north"`
/// or `true` as it is, and from a [`Parameter`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Operand {
    /// A fixed value, of the key's kind; a whole number may stand for a
    /// number with a fraction.
    Value(KeyValue),
    /// The current value of the net parameter of this name
    /// ([`NetBuilder::param`](crate::NetBuilder::param)), of a
    /// [key type](crate::KeyType) or an `Option` of one, its kind, read off
    /// its type, checked as a fixed value's is. No key can be compared with one that
    /// holds `None`, which is refused.
    Parameter(String),
}

/// A net parameter named in a standard filter in place of a fixed value:
/// `Filter::greater_than("weight", Parameter::named("limit"))`.
///
/// The parameter must exist and be of a [key type](crate::KeyType) of the
/// key's kind, or an `Option` of one, whatever it holds
/// ([`FilterRefusal::NoSuchParameter`] and the two after it).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Parameter {
    name: String,
}

impl Parameter {
    /// The net parameter of this name.
    pub fn named(name: impl Into<String>) -> Parameter {
        Parameter { name: name.into() }
    }

    /// Its name.
    pub fn name(&self) -> &str {
        &self.name
    }
}

impl From<Parameter> for Operand {
    fn from(parameter: Parameter) -> Operand {
        Operand::Parameter(parameter.name)
    }
}

/// Any value that is a key value is a fixed value to compare with, a type
/// of the designer's own that turns into one included.
impl<V: Into<KeyValue>> From<V> for Operand {
    fn from(value: V) -> Operand {
        Operand::Value(value.into())
    }
}

// ----- designer's functions ------------------------------------------------------

/// A designer's filter of one token: its name, the type of token it is
/// asked of, and the function. Made by [`Filter::function`].
///
/// Two are equal when they have the same name and are asked of the same
/// type: the name is what the definition and the wire carry, and a net
/// holds one function under a name.
#[derive(Clone)]
pub struct FilterFunction {
    name: String,
    type_id: TypeId,
    type_name: &'static str,
    /// The type of the function itself: what tells two functions under one
    /// name apart, which a build refuses.
    function: TypeId,
    /// Whether the function captures nothing, so that its type alone says
    /// which function it is.
    captures_nothing: bool,
    accepts: Arc<AcceptsFn>,
}

/// Which function a designer's filter, guard, priority or binding function
/// asks: what tells whether two arcs or two transitions ask one function,
/// whose answer of the same inputs is then one answer. A function that
/// captures nothing is known by its type, wherever its filter was made. One
/// that captures something is known by where the filter keeps it, which
/// clones of the filter share: two made in one place in the program may
/// have captured different things, which their type does not tell.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum FunctionId {
    /// A function that captures nothing, by its type.
    Type(TypeId),
    /// A function kept at this address, for as long as what it was given to
    /// holds it.
    At(usize),
}

impl FunctionId {
    /// The function of the type `function`, kept behind `kept`.
    pub(crate) fn of<F: ?Sized>(
        function: TypeId,
        captures_nothing: bool,
        kept: &Arc<F>,
    ) -> FunctionId {
        if captures_nothing {
            FunctionId::Type(function)
        } else {
            FunctionId::At(Arc::as_ptr(kept).cast::<()>().addr())
        }
    }
}

/// The erased form of a designer's filter: whether it accepts a token, no
/// for one of another type.
type AcceptsFn = dyn Fn(&dyn Any) -> bool + Send + Sync;

impl FilterFunction {
    /// Its name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The type of token it is asked of, `std::any::type_name::<T>()`.
    pub fn type_name(&self) -> &'static str {
        self.type_name
    }

    /// Which function it is.
    pub(crate) fn id(&self) -> FunctionId {
        FunctionId::of(self.function, self.captures_nothing, &self.accepts)
    }

    /// Whether it accepts this token; no for a token of another type.
    pub(crate) fn accepts(&self, value: &dyn Any) -> bool {
        (self.accepts)(value)
    }
}

/// A designer's filter over all the tokens of an arc whose count is all:
/// its name, the type of token it is handed, and the function. Made by
/// [`ResetArc::filter_all`](crate::ResetArc::filter_all) and
/// [`SurveyArc::filter_all`](crate::SurveyArc::filter_all), and by nothing
/// else, so that it cannot be written on another arc.
///
/// Equal, as a [`FilterFunction`] is, by its name and its type.
#[derive(Clone)]
pub struct FilterOverAll {
    name: String,
    type_id: TypeId,
    type_name: &'static str,
    /// The type of the function itself, and whether it captures nothing, as
    /// [`FilterFunction`] keeps them.
    function: TypeId,
    captures_nothing: bool,
    choose: Arc<ChooseFn>,
}

/// The erased form of a filter over all: handed the tokens, the positions
/// in that list of the ones it chose, in order, or what is wrong with what
/// it returned.
type ChooseFn = dyn Fn(&[&dyn Any]) -> Result<Vec<usize>, &'static str> + Send + Sync;

impl FilterOverAll {
    /// A filter over all named `name`, of `f`, which is handed the tokens
    /// and returns the ones to use, each a reference it was handed: so the
    /// types prevent most of what it could return wrongly, and the rest, a
    /// token returned twice or one from elsewhere, is checked by address
    /// each time it is asked.
    pub(crate) fn new<T, F>(name: impl Into<String>, f: F) -> FilterOverAll
    where
        T: 'static,
        F: for<'a> Fn(&[&'a T]) -> Vec<&'a T> + Send + Sync + 'static,
    {
        let choose = move |tokens: &[&dyn Any]| -> Result<Vec<usize>, &'static str> {
            let typed: Vec<&T> = tokens
                .iter()
                .map(|token| {
                    token
                        .downcast_ref::<T>()
                        .expect("a filter over all is handed tokens of its arc's place")
                })
                .collect();
            let chosen = f(&typed);
            let mut used = vec![false; typed.len()];
            let mut positions = Vec::with_capacity(chosen.len());
            for token in chosen {
                // Each token rests in an allocation of its own, one of a
                // type of no size too, so its address tells which it is.
                let at = typed
                    .iter()
                    .position(|handed| std::ptr::eq(*handed, token))
                    .ok_or("a token it was not handed")?;
                if std::mem::replace(&mut used[at], true) {
                    return Err("one token twice");
                }
                positions.push(at);
            }
            positions.sort_unstable();
            Ok(positions)
        };
        FilterOverAll {
            name: name.into(),
            type_id: TypeId::of::<T>(),
            type_name: type_name::<T>(),
            function: TypeId::of::<F>(),
            captures_nothing: size_of::<F>() == 0,
            choose: Arc::new(choose),
        }
    }

    /// Its name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The type of token it is handed, `std::any::type_name::<T>()`.
    pub fn type_name(&self) -> &'static str {
        self.type_name
    }

    /// Which function it is.
    pub(crate) fn id(&self) -> FunctionId {
        FunctionId::of(self.function, self.captures_nothing, &self.choose)
    }

    /// The positions, in `tokens`, of the tokens it chose, ascending.
    ///
    /// # Panics
    ///
    /// When it returned a token it was not handed, or one token twice: an
    /// error of the filter's, which goes on to the caller as a guard's
    /// panic does.
    pub(crate) fn choose(&self, tokens: &[&dyn Any]) -> Vec<usize> {
        match (self.choose)(tokens) {
            Ok(positions) => positions,
            Err(what) => panic!("filter over all {:?} returned {what}", self.name),
        }
    }
}

// ----- the filter --------------------------------------------------------------

/// Which tokens an arc, a query or a connection keeps: a function of one
/// token that says yes or no, or, on an arc whose count is all, a function
/// of all the tokens that returns the ones to use. See the
/// [module](crate::filter) for the standard ones.
///
/// Made by its constructors: [`Filter::equal`] and the five other
/// comparisons, [`one_of`](Filter::one_of), [`all_of`](Filter::all_of),
/// [`absent`](Filter::absent), [`present`](Filter::present),
/// [`nothing_in_flight_inside`](Filter::nothing_in_flight_inside) and
/// [`function`](Filter::function). A filter over all is made
/// on its arc ([`ResetArc::filter_all`](crate::ResetArc::filter_all)).
///
/// `#[non_exhaustive]`: match with a `_` arm.
///
/// With the `serde` feature it is `Serialize` in the protocol's shape, one
/// object with `"function"` first: `{"function": "greater_than", "key":
/// "weight", "value": 20.0}`, with `"parameter": name` in place of `value`,
/// `"values"` for `one_of`, `"filters"` for `all_of`, the key alone for
/// `absent` and `present`, `nothing_in_flight_inside` by its name alone, and
/// a designer's by its name alone,
/// `{"function": "even_zone"}`, with `"over": "all"` for a filter over all.
#[derive(Clone)]
#[non_exhaustive]
pub enum Filter {
    /// A key compared with a fixed value or a net parameter:
    /// [`Filter::equal`] and the five others.
    Compare {
        /// The key's name.
        key: String,
        /// How.
        comparison: Comparison,
        /// With what.
        operand: Operand,
    },
    /// `one_of`: the key is one of these fixed values.
    OneOf {
        /// The key's name.
        key: String,
        /// The values, at least one, of the key's kind.
        values: Vec<KeyValue>,
    },
    /// `all_of`: every one of these filters accepts.
    AllOf {
        /// The filters, at least one, none over all.
        filters: Vec<Filter>,
    },
    /// `absent`: the token lacks the key.
    Absent {
        /// The key's name.
        key: String,
    },
    /// `present`: the token has the key.
    Present {
        /// The key's name.
        key: String,
    },
    /// `nothing_in_flight_inside`: no net the token carries has a firing in
    /// flight, at any depth
    /// ([`Filter::nothing_in_flight_inside`]).
    NothingInFlightInside,
    /// A designer's filter of one token: [`Filter::function`].
    Function(FilterFunction),
    /// A designer's filter over all the tokens of an arc whose count is
    /// all: [`ResetArc::filter_all`](crate::ResetArc::filter_all).
    OverAll(FilterOverAll),
}

fn compare(key: impl Into<String>, comparison: Comparison, operand: impl Into<Operand>) -> Filter {
    Filter::Compare {
        key: key.into(),
        comparison,
        operand: operand.into(),
    }
}

impl Filter {
    /// `equal`: the token's `key` is `operand`, a fixed value or a
    /// [`Parameter`]. Refused on a key that is a number with a fraction.
    pub fn equal(key: impl Into<String>, operand: impl Into<Operand>) -> Filter {
        compare(key, Comparison::Equal, operand)
    }

    /// `not_equal`: the token's `key` is not `operand`, or the token lacks
    /// the key. Refused on a key that is a number with a fraction.
    pub fn not_equal(key: impl Into<String>, operand: impl Into<Operand>) -> Filter {
        compare(key, Comparison::NotEqual, operand)
    }

    /// `less_than`: the token's `key` is less than `operand`. Refused on a
    /// key that is true or false.
    pub fn less_than(key: impl Into<String>, operand: impl Into<Operand>) -> Filter {
        compare(key, Comparison::LessThan, operand)
    }

    /// `at_most`: the token's `key` is at most `operand`. Refused on a key
    /// that is true or false.
    pub fn at_most(key: impl Into<String>, operand: impl Into<Operand>) -> Filter {
        compare(key, Comparison::AtMost, operand)
    }

    /// `greater_than`: the token's `key` is greater than `operand`. Refused
    /// on a key that is true or false.
    pub fn greater_than(key: impl Into<String>, operand: impl Into<Operand>) -> Filter {
        compare(key, Comparison::GreaterThan, operand)
    }

    /// `at_least`: the token's `key` is at least `operand`. Refused on a key
    /// that is true or false.
    pub fn at_least(key: impl Into<String>, operand: impl Into<Operand>) -> Filter {
        compare(key, Comparison::AtLeast, operand)
    }

    /// `one_of`: the token's `key` is one of `values`, each of the key's
    /// kind. Refused with no values, and on a key that is a number with a
    /// fraction.
    pub fn one_of<V: Into<KeyValue>>(
        key: impl Into<String>,
        values: impl IntoIterator<Item = V>,
    ) -> Filter {
        Filter::OneOf {
            key: key.into(),
            values: values.into_iter().map(Into::into).collect(),
        }
    }

    /// `all_of`: every one of `filters` accepts the token. Refused with no
    /// filters.
    pub fn all_of(filters: impl IntoIterator<Item = Filter>) -> Filter {
        Filter::AllOf {
            filters: filters.into_iter().collect(),
        }
    }

    /// `absent`: the token lacks `key`. On a key that always has a value it
    /// accepts nothing, and is allowed.
    pub fn absent(key: impl Into<String>) -> Filter {
        Filter::Absent { key: key.into() }
    }

    /// `present`: the token has `key`. On a key that always has a value it
    /// accepts everything, and is allowed.
    pub fn present(key: impl Into<String>) -> Filter {
        Filter::Present { key: key.into() }
    }

    /// `nothing_in_flight_inside`: no net the token carries has a firing in
    /// flight, at any depth. For an arc whose transition waits for the work
    /// inside to end, as one that only passes its tokens on otherwise does
    /// not. A firing reserved or between tries is not counted.
    ///
    /// A token refused is passed over, and one accepted behind it is taken.
    /// While it has accepted none and its transition has no binding,
    /// [`TransitionStatus::waiting_for_work_inside`](crate::TransitionStatus::waiting_for_work_inside)
    /// names the firing in flight in the first token refused. In an
    /// [`all_of`](Filter::all_of) it is asked last. It holds no net still, so
    /// a net in which a function always runs can keep the transition waiting.
    /// On an arc at a place that holds nets alone: refused when the net is
    /// built at any other ([`BuildError::FilterRefused`](crate::BuildError::FilterRefused)),
    /// and in a query.
    ///
    /// ```
    /// use petritype::{Filter, Lent, Net, NetBuilder, TakeArc};
    ///
    /// let mut b = NetBuilder::new();
    /// let waiting = b.place_nested::<Net>("Waiting");
    /// let lobby = b.place_nested::<Net>("Lobby");
    /// b.transition(
    ///     "Assign",
    ///     (TakeArc::new(waiting).filter(Filter::nothing_in_flight_inside()).named("player"),),
    ///     (lobby.named("player").passing_on("player"),),
    ///     |player: Lent<Net>| (player.pass_on(),),
    /// );
    /// b.build()?;
    /// # Ok::<(), petritype::BuildError>(())
    /// ```
    pub fn nothing_in_flight_inside() -> Filter {
        Filter::NothingInFlightInside
    }

    /// Whether this filter, or one it joins, accepts only a token none of
    /// whose nets has a firing in flight
    /// ([`nothing_in_flight_inside`](Filter::nothing_in_flight_inside)).
    ///
    /// Hidden: for the crates that draw and serve a net.
    #[doc(hidden)]
    pub fn asks_inside(&self) -> bool {
        match self {
            Filter::NothingInFlightInside => true,
            Filter::AllOf { filters } => filters.iter().any(Filter::asks_inside),
            _ => false,
        }
    }

    /// A designer's filter: `accepts`, named `name`, handed one token of
    /// type `T` and nothing else, answering yes or no. It needs no key.
    ///
    /// The name is what the wire and a drawing show of it. Its arc's place
    /// must hold tokens of type `T`, checked when the net is built
    /// ([`FilterRefusal::FunctionOfAnotherType`]); in a query, a place of
    /// another type contributes nothing. Like a guard it gives the same
    /// answer for the same token, and a panic in it goes on to the caller
    /// of whatever asked it, as a guard's does. In one piece of work, a
    /// choice, a step or a state told, it is asked once of a token, whichever
    /// arcs carry it. Give those arcs clones of one filter where the function
    /// captures something: two made apart are two functions, each asked.
    /// Changing the token through interior mutability here, a lock or an
    /// atomic reached through `&T`, is bad practice and at the designer's own
    /// risk: nothing undoes it.
    ///
    /// ```
    /// use petritype::{Filter, Launch, Lent, NetBuilder, TakeArc};
    ///
    /// let mut b = NetBuilder::new();
    /// let held = b.place::<u32>("Held");
    /// let even = b.place::<u32>("Even");
    /// b.seed(held, [3, 4]);
    /// b.transition(
    ///     "Claim",
    ///     (TakeArc::new(held).filter(Filter::function("even", |n: &u32| n % 2 == 0)).named("n"),),
    ///     (even.named("even").passing_on("n"),),
    ///     |n: Lent<u32>| (n.pass_on(),),
    /// );
    /// let mut net = b.build()?;
    /// net.fire_with(None, Launch::WAIT)?;
    /// assert_eq!(net.count(even.id()), 1);
    /// assert!(net.fire(None)?.is_none(), "3 is odd");
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn function<T, F>(name: impl Into<String>, accepts: F) -> Filter
    where
        T: 'static,
        F: Fn(&T) -> bool + Send + Sync + 'static,
    {
        Filter::Function(FilterFunction {
            name: name.into(),
            type_id: TypeId::of::<T>(),
            type_name: type_name::<T>(),
            function: TypeId::of::<F>(),
            captures_nothing: size_of::<F>() == 0,
            accepts: Arc::new(move |value: &dyn Any| {
                value.downcast_ref::<T>().is_some_and(&accepts)
            }),
        })
    }

    /// The function's name: the standard one's on the wire (`"equal"`,
    /// `"one_of"`, ...), or the designer's own.
    pub fn name(&self) -> &str {
        match self {
            Filter::Compare { comparison, .. } => comparison.name(),
            Filter::OneOf { .. } => "one_of",
            Filter::AllOf { .. } => "all_of",
            Filter::Absent { .. } => "absent",
            Filter::Present { .. } => "present",
            Filter::NothingInFlightInside => "nothing_in_flight_inside",
            Filter::Function(function) => function.name(),
            Filter::OverAll(over_all) => over_all.name(),
        }
    }

    /// Whether this is a standard filter, which is data and every runner
    /// has, with every filter it joins standard too.
    pub fn is_standard(&self) -> bool {
        match self {
            Filter::Function(_) | Filter::OverAll(_) => false,
            Filter::AllOf { filters } => filters.iter().all(Filter::is_standard),
            _ => true,
        }
    }

    /// The filter over all, if this is one.
    pub(crate) fn over_all(&self) -> Option<&FilterOverAll> {
        match self {
            Filter::OverAll(over_all) => Some(over_all),
            _ => None,
        }
    }

    /// Every key a standard filter in this one names, `all_of` searched, in
    /// the order they are written.
    pub(crate) fn keys(&self) -> Vec<&str> {
        let mut found = Vec::new();
        self.visit(&mut |filter| match filter {
            Filter::Compare { key, .. }
            | Filter::OneOf { key, .. }
            | Filter::Absent { key }
            | Filter::Present { key } => found.push(key.as_str()),
            _ => {}
        });
        found
    }

    /// Calls `f` with this filter and each one `all_of` joins, depth first.
    fn visit<'f>(&'f self, f: &mut impl FnMut(&'f Filter)) {
        f(self);
        if let Filter::AllOf { filters } = self {
            for filter in filters {
                filter.visit(f);
            }
        }
    }

    /// Each part, at any depth, that would compare a key of the place `meta` describes
    /// with a parameter of which `holds_none` is so, as the refusal of it.
    pub(crate) fn refusals_of_none(
        &self,
        meta: &PlaceMeta,
        holds_none: impl Fn(&str) -> bool,
    ) -> Vec<FilterRefusal> {
        let mut found = Vec::new();
        self.visit(&mut |filter| {
            if let Filter::Compare {
                key,
                operand: Operand::Parameter(name),
                ..
            } = filter
                && holds_none(name)
                && let Some(info) = meta.key_info(key)
            {
                found.push(FilterRefusal::ParameterHoldsNone {
                    place: meta.name.clone(),
                    key: key.clone(),
                    kind: info.kind,
                    function: filter.name().to_owned(),
                    parameter: name.clone(),
                });
            }
        });
        found
    }

    /// The names of the parameters this filter compares a key with, at any
    /// depth.
    pub(crate) fn parameters(&self) -> Vec<&str> {
        let mut found = Vec::new();
        self.visit(&mut |filter| {
            if let Filter::Compare {
                operand: Operand::Parameter(name),
                ..
            } = filter
            {
                found.push(name.as_str());
            }
        });
        found
    }

    /// Every designer's filter in this one, as its name and what makes it
    /// that function: the function's type, the type of token it is asked
    /// of, and whether it is over all. Two that differ in any of these
    /// under one name are two functions, which a build refuses.
    pub(crate) fn designers(&self) -> Vec<(&str, (TypeId, TypeId, bool))> {
        let mut found = Vec::new();
        self.visit(&mut |filter| match filter {
            Filter::Function(f) => found.push((f.name(), (f.function, f.type_id, false))),
            Filter::OverAll(f) => found.push((f.name(), (f.function, f.type_id, true))),
            _ => {}
        });
        found
    }

    /// Whether this filter and `other` are written alike and ask the same designer's
    /// functions ([`FunctionId`]), so that they accept the same tokens. Two closures
    /// that capture something are the same function only where one filter is a clone
    /// of the other.
    pub(crate) fn asks_the_same_as(&self, other: &Filter) -> bool {
        self == other && self.function_ids() == other.function_ids()
    }

    /// Which function each designer's filter in this one asks.
    pub(crate) fn function_ids(&self) -> Vec<FunctionId> {
        let mut found = Vec::new();
        self.visit(&mut |filter| match filter {
            Filter::Function(function) => found.push(function.id()),
            Filter::OverAll(over_all) => found.push(over_all.id()),
            _ => {}
        });
        found
    }

    /// Every token type a designer's filter in this one is asked of, as
    /// `(name, type)`.
    fn functions(&self) -> Vec<(&str, TypeId, &'static str)> {
        let mut found = Vec::new();
        self.visit(&mut |filter| match filter {
            Filter::Function(function) => {
                found.push((function.name(), function.type_id, function.type_name))
            }
            Filter::OverAll(over_all) => {
                found.push((over_all.name(), over_all.type_id, over_all.type_name))
            }
            _ => {}
        });
        found
    }

    /// What is refused in this filter whatever place it is asked of: a
    /// filter over all anywhere but alone on its arc (`alone` says whether
    /// it may stand here, at the top), a key that is the empty string, `one_of`
    /// with no values and `all_of` with none; the first of them.
    pub(crate) fn refusal(&self, alone: bool) -> Result<(), FilterRefusal> {
        self.refusals(alone).into_iter().next().map_or(Ok(()), Err)
    }

    /// Every [`refusal`](Filter::refusal), in the order written.
    pub(crate) fn refusals(&self, alone: bool) -> Vec<FilterRefusal> {
        let mut refused = Vec::new();
        if alone && matches!(self, Filter::OverAll(_)) {
            return refused;
        }
        self.visit(&mut |filter| {
            refused.extend(match filter {
                Filter::OverAll(over_all) => Some(FilterRefusal::OverAllMisplaced {
                    name: over_all.name.clone(),
                }),
                Filter::Compare { key, .. }
                | Filter::OneOf { key, .. }
                | Filter::Absent { key }
                | Filter::Present { key }
                    if key.is_empty() =>
                {
                    Some(FilterRefusal::EmptyKey {
                        function: filter.name().to_owned(),
                    })
                }
                Filter::OneOf { key, values } if values.is_empty() => {
                    Some(FilterRefusal::EmptyOneOf { key: key.clone() })
                }
                Filter::AllOf { filters } if filters.is_empty() => Some(FilterRefusal::EmptyAllOf),
                _ => None,
            });
        });
        refused
    }

    /// Whether this filter reads one of the keys that the library gives the tokens
    /// of the place `meta` describes.
    pub(crate) fn reads_a_net_key(&self, meta: &PlaceMeta) -> bool {
        let mut keys = self.keys().into_iter();
        keys.any(|key| meta.net_key(key).is_some())
    }

    /// Whether this filter is asked of a place at all in a query: the
    /// tokens of the place have every key a standard filter in it names, and
    /// are of the type every designer's filter in it is asked of. A place that
    /// does not take part contributes nothing.
    pub(crate) fn takes_part(&self, meta: &PlaceMeta) -> bool {
        let has = |key: &str| meta.key_info(key).is_some();
        self.keys().into_iter().all(has)
            && self
                .functions()
                .into_iter()
                .all(|(_, type_id, _)| type_id == meta.type_id)
    }

    /// What is refused in this filter asked of the tokens of the place
    /// `meta` describes, place-independent refusals aside
    /// ([`refusal`](Filter::refusal)): a key the place does not declare,
    /// equality on a key with a fraction, order on a key that is true or
    /// false, a value of another kind than its key, a parameter the net
    /// does not have, one of another type than a key type and one of
    /// another kind, a designer's filter of another type of token, and
    /// nothing in flight inside where the place holds no nets.
    ///
    /// A query asks it only of a place that takes part in it
    /// ([`takes_part`](Filter::takes_part)): any other contributes nothing,
    /// and judges no part of the filter.
    pub(crate) fn refusal_on(
        &self,
        meta: &PlaceMeta,
        params: &[ParamSlot],
    ) -> Result<(), FilterRefusal> {
        let refused = self.refusals_on(meta, params);
        refused.into_iter().next().map_or(Ok(()), Err)
    }

    /// Every [`refusal_on`](Filter::refusal_on), in the order written: of each
    /// filter in this one its first, but each value of another kind than its key.
    /// A key that is the empty string is refused for itself.
    pub(crate) fn refusals_on(&self, meta: &PlaceMeta, params: &[ParamSlot]) -> Vec<FilterRefusal> {
        let place = || meta.name.clone();
        let mut refused = Vec::new();
        self.visit(&mut |filter| {
            let found = (|| {
                let function = match filter {
                    Filter::Function(function) => {
                        Some((function.name(), function.type_id, function.type_name))
                    }
                    Filter::OverAll(over_all) => {
                        Some((over_all.name(), over_all.type_id, over_all.type_name))
                    }
                    _ => None,
                };
                if let Some((name, type_id, expected)) = function
                    && type_id != meta.type_id
                {
                    return Err(FilterRefusal::FunctionOfAnotherType {
                        name: name.to_owned(),
                        place: place(),
                        expected,
                        found: meta.type_name,
                    });
                }
                if matches!(filter, Filter::NothingInFlightInside) && meta.nested.is_none() {
                    return Err(FilterRefusal::HoldsNoNets { place: place() });
                }
                let key = match filter {
                    Filter::Compare { key, .. }
                    | Filter::OneOf { key, .. }
                    | Filter::Absent { key }
                    | Filter::Present { key } => key.as_str(),
                    _ => return Ok(()),
                };
                if key.is_empty() {
                    return Ok(());
                }
                let Some(info) = meta.key_info(key) else {
                    return Err(FilterRefusal::KeyNotDeclared {
                        place: place(),
                        key: key.to_owned(),
                    });
                };
                let kind = info.kind;
                let equality = match filter {
                    Filter::Compare { comparison, .. } => !comparison.orders(),
                    Filter::OneOf { .. } => true,
                    _ => false,
                };
                if equality && kind == KeyKind::Float {
                    return Err(FilterRefusal::EqualityOnFraction {
                        place: place(),
                        key: key.to_owned(),
                        function: filter.name().to_owned(),
                    });
                }
                if let Filter::Compare { comparison, .. } = filter
                    && comparison.orders()
                    && kind == KeyKind::Bool
                {
                    return Err(FilterRefusal::OrderOnBoolean {
                        place: place(),
                        key: key.to_owned(),
                        function: filter.name().to_owned(),
                    });
                }
                let fits = |found: KeyKind| {
                    found == kind || (kind == KeyKind::Float && found == KeyKind::Int)
                };
                match filter {
                    Filter::Compare {
                        operand: Operand::Value(value),
                        ..
                    } => {
                        if !fits(value.kind()) {
                            return Err(FilterRefusal::ValueOfAnotherKind {
                                place: place(),
                                key: key.to_owned(),
                                kind,
                                value: value.clone(),
                            });
                        }
                    }
                    Filter::OneOf { values, .. } => {
                        let unfit = values.iter().filter(|value| !fits(value.kind()));
                        refused.extend(unfit.map(|value| FilterRefusal::ValueOfAnotherKind {
                            place: place(),
                            key: key.to_owned(),
                            kind,
                            value: value.clone(),
                        }));
                    }
                    Filter::Compare {
                        operand: Operand::Parameter(name),
                        ..
                    } => {
                        let Some(slot) = param_slot(params, name) else {
                            return Err(FilterRefusal::NoSuchParameter { name: name.clone() });
                        };
                        // Its kind is its type's, whatever it holds.
                        let Some(parameter_kind) = slot.key_kind() else {
                            return Err(FilterRefusal::ParameterOfAnotherType {
                                name: name.clone(),
                                type_name: slot.type_name,
                            });
                        };
                        if !fits(parameter_kind) {
                            return Err(FilterRefusal::ParameterOfAnotherKind {
                                place: place(),
                                key: key.to_owned(),
                                kind,
                                parameter: name.clone(),
                                parameter_kind,
                            });
                        }
                        if slot.key().is_none() {
                            refused.extend(filter.refusals_of_none(meta, |_| true));
                        }
                    }
                    _ => {}
                }
                Ok(())
            })();
            refused.extend(found.err());
        });
        refused
    }

    /// The filter with every parameter read from `params`: the form it is
    /// asked in of the tokens of a place that carry nets where `nested`, and
    /// whose keys `quiescent` and `completed` are then the library's.
    pub(crate) fn resolve_in<'f>(&'f self, params: &[ParamSlot], nested: bool) -> Resolved<'f> {
        Resolved {
            node: Node::of(self, params, nested),
            asks_inside: self.asks_inside(),
        }
    }
}

/// [`Filter::resolve_in`] for an arc that may have no filter, which
/// accepts every token.
pub(crate) fn resolve<'f>(
    filter: Option<&'f Filter>,
    params: &[ParamSlot],
    nested: bool,
) -> Resolved<'f> {
    match filter {
        Some(filter) => filter.resolve_in(params, nested),
        None => Resolved {
            node: None,
            asks_inside: false,
        },
    }
}

impl fmt::Debug for Filter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Filter::Compare {
                key,
                comparison,
                operand,
            } => f
                .debug_struct(comparison.name())
                .field("key", key)
                .field("operand", operand)
                .finish(),
            Filter::OneOf { key, values } => f
                .debug_struct("one_of")
                .field("key", key)
                .field("values", values)
                .finish(),
            Filter::AllOf { filters } => f.debug_tuple("all_of").field(filters).finish(),
            Filter::Absent { key } => f.debug_struct("absent").field("key", key).finish(),
            Filter::Present { key } => f.debug_struct("present").field("key", key).finish(),
            Filter::NothingInFlightInside => f.write_str(self.name()),
            Filter::Function(function) => fmt::Debug::fmt(function, f),
            Filter::OverAll(over_all) => fmt::Debug::fmt(over_all, f),
        }
    }
}

impl fmt::Debug for FilterFunction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FilterFunction")
            .field("name", &self.name)
            .field("type_name", &self.type_name)
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for FilterOverAll {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FilterOverAll")
            .field("name", &self.name)
            .field("type_name", &self.type_name)
            .finish_non_exhaustive()
    }
}

impl PartialEq for FilterFunction {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name && self.type_id == other.type_id
    }
}

impl Eq for FilterFunction {}

impl std::hash::Hash for FilterFunction {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.name.hash(state);
        self.type_id.hash(state);
    }
}

impl PartialEq for FilterOverAll {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name && self.type_id == other.type_id
    }
}

impl Eq for FilterOverAll {}

impl std::hash::Hash for FilterOverAll {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.name.hash(state);
        self.type_id.hash(state);
    }
}

impl PartialEq for Filter {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (
                Filter::Compare {
                    key,
                    comparison,
                    operand,
                },
                Filter::Compare {
                    key: k,
                    comparison: c,
                    operand: o,
                },
            ) => key == k && comparison == c && operand == o,
            (Filter::OneOf { key, values }, Filter::OneOf { key: k, values: v }) => {
                key == k && values == v
            }
            (Filter::AllOf { filters }, Filter::AllOf { filters: f }) => filters == f,
            (Filter::Absent { key }, Filter::Absent { key: k })
            | (Filter::Present { key }, Filter::Present { key: k }) => key == k,
            (Filter::NothingInFlightInside, Filter::NothingInFlightInside) => true,
            (Filter::Function(a), Filter::Function(b)) => a == b,
            (Filter::OverAll(a), Filter::OverAll(b)) => a == b,
            _ => false,
        }
    }
}

impl Eq for Filter {}

impl std::hash::Hash for Filter {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        std::mem::discriminant(self).hash(state);
        match self {
            Filter::Compare {
                key,
                comparison,
                operand,
            } => (key, comparison, operand).hash(state),
            Filter::OneOf { key, values } => (key, values).hash(state),
            Filter::AllOf { filters } => filters.hash(state),
            Filter::Absent { key } | Filter::Present { key } => key.hash(state),
            Filter::NothingInFlightInside => {}
            Filter::Function(function) => function.hash(state),
            Filter::OverAll(over_all) => over_all.hash(state),
        }
    }
}

#[cfg(feature = "serde")]
impl serde::Serialize for Filter {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut map = serializer.serialize_map(None)?;
        map.serialize_entry("function", self.name())?;
        match self {
            Filter::Compare { key, operand, .. } => {
                map.serialize_entry("key", key)?;
                match operand {
                    Operand::Value(value) => map.serialize_entry("value", value)?,
                    Operand::Parameter(name) => map.serialize_entry("parameter", name)?,
                }
            }
            Filter::OneOf { key, values } => {
                map.serialize_entry("key", key)?;
                map.serialize_entry("values", values)?;
            }
            Filter::AllOf { filters } => map.serialize_entry("filters", filters)?,
            Filter::Absent { key } | Filter::Present { key } => map.serialize_entry("key", key)?,
            Filter::NothingInFlightInside | Filter::Function(_) => {}
            Filter::OverAll(_) => map.serialize_entry("over", "all")?,
        }
        map.end()
    }
}

// ----- the query ---------------------------------------------------------------

/// What [`Net::query`](crate::Net::query) is asked: a filter, and the
/// places it may be limited to, beside the filter rather than in it.
///
/// No filter keeps every token; [`places`](Query::places) limits the query
/// to places by id, and [`prefix`](Query::prefix) to the places whose name
/// begins with it, the way a viewer names a subsystem. Plain data, built
/// with the chainable methods or as a struct, and from a filter alone with
/// `From`.
///
/// ```
/// use petritype::{Filter, Query};
///
/// let birds = Query::new().with_filter(Filter::equal("class", "Bird")).with_prefix("Forest");
/// assert_eq!(birds.prefix.as_deref(), Some("Forest"));
/// assert_eq!(Query::from(Filter::present("class")).places, None);
/// ```
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Query {
    /// The filter every token kept passes, or `None` for every token.
    pub filter: Option<Filter>,
    /// The places to look in, by id, or `None` for every place.
    pub places: Option<Vec<PlaceId>>,
    /// The start of the name of every place to look in, or `None` for any
    /// name.
    pub prefix: Option<String>,
}

impl Query {
    /// The query that keeps every token of every place.
    pub fn new() -> Query {
        Query::default()
    }

    /// Keeps only the tokens `filter` accepts.
    pub fn with_filter(mut self, filter: Filter) -> Query {
        self.filter = Some(filter);
        self
    }

    /// Looks only in these places. A place that is not in the net makes
    /// [`Net::query`](crate::Net::query) fail with
    /// [`NetError::NoSuchPlace`](crate::NetError::NoSuchPlace).
    pub fn in_places(mut self, places: impl IntoIterator<Item = PlaceId>) -> Query {
        self.places = Some(places.into_iter().collect());
        self
    }

    /// Looks only in the places whose name begins with `prefix`.
    pub fn with_prefix(mut self, prefix: impl Into<String>) -> Query {
        self.prefix = Some(prefix.into());
        self
    }

    /// Whether the query looks in this place at all, by its id and name.
    pub(crate) fn covers(&self, place: PlaceId, name: &str) -> bool {
        self.places
            .as_ref()
            .is_none_or(|places| places.contains(&place))
            && self
                .prefix
                .as_deref()
                .is_none_or(|prefix| name.starts_with(prefix))
    }
}

impl From<Filter> for Query {
    fn from(filter: Filter) -> Query {
        Query::new().with_filter(filter)
    }
}

// ----- asking a filter of tokens -------------------------------------------------

/// Whether a net the token `value` carries, at a place whose tokens carry nets
/// as `nested` says, has a firing in flight, at any depth: what
/// [`Filter::nothing_in_flight_inside`] refuses.
pub(crate) fn in_flight_inside(nested: Option<NestedVtable>, value: &dyn Any) -> bool {
    nested.is_some_and(|nested| {
        (nested.nets)(value)
            .iter()
            .any(|(_, net)| net.is_busy_carried(false))
    })
}

/// A filter with every parameter read: what is asked of one token at a
/// time, by an arc, a query and a `same_key` pairing alike.
#[derive(Debug)]
pub(crate) struct Resolved<'f> {
    /// What it asks of a token's keys and value; `None` accepts everything.
    node: Option<Node<'f>>,
    /// Whether it then asks, last, that none of the token's nets has a firing
    /// in flight ([`Filter::nothing_in_flight_inside`]).
    asks_inside: bool,
}

#[derive(Debug)]
enum Node<'f> {
    Compare {
        key: &'f str,
        comparison: Comparison,
        /// The value compared with; `None` for a parameter that holds `None`
        /// now, which, like a missing key, is equal to nothing.
        value: Option<KeyValue>,
    },
    OneOf {
        key: &'f str,
        values: &'f [KeyValue],
    },
    AllOf(Vec<Node<'f>>),
    Absent(&'f str),
    Present(&'f str),
    /// A part that names a key the library gives a token that carries nets: which
    /// of its values it accepts.
    NetKey {
        key: NetKey,
        takes: Takes,
    },
    Function(&'f FilterFunction),
    /// Asked of all the tokens at once ([`Resolved::over_all`]), never of
    /// one.
    OverAll,
    /// The key equals a value another arc's token gave it, as `same_key`
    /// asks of the later arc of its pair ([`Resolved::pin`]); `None`, a
    /// token that lacks its key, pairs with nothing.
    Pin {
        key: &'f str,
        value: Option<KeyValue>,
    },
}

impl<'f> Node<'f> {
    /// `None` where it asks nothing of the token's keys and value.
    fn of(filter: &'f Filter, params: &[ParamSlot], nested: bool) -> Option<Node<'f>> {
        let node = Node::of_keys(filter, params, nested)?;
        let key = match node {
            Node::Compare { key, .. } | Node::OneOf { key, .. } => key,
            Node::Absent(key) | Node::Present(key) => key,
            _ => return Some(node),
        };
        let Some(key) = NetKey::named(key).filter(|_| nested) else {
            return Some(node);
        };
        // The key is true, false or absent, so what the part says of each is all
        // it says.
        let says = |value: Option<bool>| {
            let keys = value.map(|value| (key.name(), KeyValue::Bool(value)));
            let mut asked = Asked {
                function: &mut |_| false,
                net_key: &mut |_, _| false,
            };
            node.accepts(&keys.into_iter().collect(), &mut asked)
        };
        let takes = Takes {
            yes: says(Some(true)),
            no: says(Some(false)),
            absent: says(None),
        };
        Some(Node::NetKey { key, takes })
    }

    /// [`of`](Node::of), each key read as one that the place declares.
    fn of_keys(filter: &'f Filter, params: &[ParamSlot], nested: bool) -> Option<Node<'f>> {
        Some(match filter {
            Filter::Compare {
                key,
                comparison,
                operand,
            } => Node::Compare {
                key,
                comparison: *comparison,
                value: match operand {
                    Operand::Value(value) => Some(value.clone()),
                    Operand::Parameter(name) => {
                        param_slot(params, name).and_then(ParamSlot::key).cloned()
                    }
                },
            },
            Filter::OneOf { key, values } => Node::OneOf { key, values },
            Filter::AllOf { filters } => Node::AllOf(
                filters
                    .iter()
                    .filter_map(|filter| Node::of(filter, params, nested))
                    .collect(),
            ),
            Filter::Absent { key } => Node::Absent(key),
            Filter::Present { key } => Node::Present(key),
            Filter::NothingInFlightInside => return None,
            Filter::Function(function) => Node::Function(function),
            Filter::OverAll(_) => Node::OverAll,
        })
    }

    /// Whether a token with these keys passes, `ask` answering for each
    /// designer's filter and for the keys the library gives it.
    fn accepts(&self, keys: &Keys, ask: &mut Asked<'_>) -> bool {
        match self {
            Node::Compare {
                key,
                comparison,
                value: against,
            } => match (keys.get(key), against) {
                (Some(have), Some(against)) => order(have, against)
                    .map_or(*comparison == Comparison::NotEqual, |ordering| {
                        comparison.passes(ordering)
                    }),
                // A missing key, or a parameter that holds `None`, is equal
                // to nothing and has no order.
                _ => *comparison == Comparison::NotEqual,
            },
            Node::OneOf { key, values } => keys.get(key).is_some_and(|have| values.contains(have)),
            Node::AllOf(nodes) => nodes.iter().all(|node| node.accepts(keys, ask)),
            Node::Absent(key) => keys.get(key).is_none(),
            Node::Present(key) => keys.get(key).is_some(),
            Node::NetKey { key, takes } => (ask.net_key)(*key, *takes),
            Node::Function(function) => (ask.function)(function),
            Node::OverAll => false,
            Node::Pin { key, value } => value
                .as_ref()
                .is_some_and(|value| keys.get(key) == Some(value)),
        }
    }

    /// Whether the token's keys alone decide, and only through equality:
    /// what lets the index answer without a key being read.
    fn by_index(&self) -> bool {
        match self {
            Node::Compare { comparison, .. } => *comparison == Comparison::Equal,
            Node::OneOf { .. } | Node::Pin { .. } => true,
            Node::AllOf(nodes) => nodes.iter().all(Node::by_index),
            _ => false,
        }
    }

    /// The equalities a token must meet, as `(key, values)`, one of whose
    /// values it must hold for each key: what the index finds candidates
    /// by. A parameter that holds `None` gives its key no values, which no
    /// token holds one of.
    fn equalities<'s>(&'s self, out: &mut Vec<(&'f str, &'s [KeyValue])>) {
        match self {
            Node::Compare {
                key,
                comparison: Comparison::Equal,
                value,
            } => out.push((key, value.as_slice())),
            Node::OneOf { key, values } => out.push((key, values)),
            Node::Pin { key, value } => out.push((key, value.as_slice())),
            Node::AllOf(nodes) => {
                for node in nodes {
                    node.equalities(out);
                }
            }
            _ => {}
        }
    }
}

/// What a filter asks beside a token's kept keys.
pub(crate) struct Asked<'a> {
    /// Whether a designer's filter accepts the token.
    pub(crate) function: &'a mut dyn FnMut(&FilterFunction) -> bool,
    /// Whether this key of the token has one of these values.
    pub(crate) net_key: &'a mut dyn FnMut(NetKey, Takes) -> bool,
}

/// How a key compares with a value: by value within a kind, and a whole
/// number with a fraction as numbers; `None` across any other two kinds,
/// which are never equal and have no order between them.
fn order(have: &KeyValue, against: &KeyValue) -> Option<Ordering> {
    match (have, against) {
        (KeyValue::Float(a), KeyValue::Int(b)) => compare_whole(*a, *b),
        (KeyValue::Int(a), KeyValue::Float(b)) => compare_whole(*b, *a).map(Ordering::reverse),
        _ if have.kind() == against.kind() => Some(have.cmp(against)),
        _ => None,
    }
}

impl<'f> Resolved<'f> {
    /// Whether it accepts every token: an arc or a query with no filter.
    pub(crate) fn is_everything(&self) -> bool {
        self.node.is_none() && !self.asks_inside
    }

    /// Whether a token with these keys and this value, of the place `meta`
    /// describes, passes, each designer's filter asked and each of the library's
    /// keys worked out where the filter comes to it.
    pub(crate) fn accepts(&self, keys: &Keys, value: &dyn Any, meta: &PlaceMeta) -> bool {
        let mut asked = Asked {
            function: &mut |function| function.accepts(value),
            net_key: &mut |key, takes| {
                let at = (PlaceId(0), crate::ids::TokenId(0));
                takes.takes(key.read(meta, value, at, takes).value)
            },
        };
        self.accepts_by(keys, &mut asked)
            && !(self.asks_inside && in_flight_inside(meta.nested, value))
    }

    /// Whether a token with these keys passes, `ask` answering for each
    /// designer's filter and for the keys the library gives it, in the order an arc asks
    /// them, nothing asked once one part refuses: but for whether its nets
    /// have a firing in flight, which is asked last
    /// ([`asks_inside`](Resolved::asks_inside)).
    pub(crate) fn accepts_by(&self, keys: &Keys, ask: &mut Asked<'_>) -> bool {
        self.node
            .as_ref()
            .is_none_or(|node| node.accepts(keys, ask))
    }

    /// Whether it accepts only a token none of whose nets has a firing in
    /// flight ([`in_flight_inside`]).
    pub(crate) fn asks_inside(&self) -> bool {
        self.asks_inside
    }

    /// Whether the index alone decides: every part of the filter asks a
    /// key for equality.
    pub(crate) fn by_index(&self) -> bool {
        !self.asks_inside && self.node.as_ref().is_some_and(Node::by_index)
    }

    /// The equalities a token must meet, for the index; empty when there
    /// are none, and the place is read instead.
    pub(crate) fn equalities(&self) -> Vec<(&'f str, &[KeyValue])> {
        let mut out = Vec::new();
        if let Some(node) = &self.node {
            node.equalities(&mut out);
        }
        out
    }

    /// Adds the condition that the token's `key` equals `value`, a value
    /// another arc's token has for a key of its own: what `same_key` asks
    /// of the later arc of its pair. `None`, from a token that lacks its
    /// key, pairs with nothing.
    pub(crate) fn pin(&mut self, key: &'f str, value: Option<KeyValue>) {
        let pin = Node::Pin { key, value };
        self.node = Some(match self.node.take() {
            None => pin,
            Some(Node::AllOf(mut nodes)) => {
                nodes.push(pin);
                Node::AllOf(nodes)
            }
            Some(node) => Node::AllOf(vec![node, pin]),
        });
    }

    /// The values its keys are pinned to ([`pin`](Resolved::pin)), in the
    /// order pinned; none where it is not.
    pub(crate) fn pinned(&self) -> Vec<Option<KeyValue>> {
        let pinned = |node: &Node<'_>| match node {
            Node::Pin { value, .. } => Some(value.clone()),
            _ => None,
        };
        match &self.node {
            Some(Node::AllOf(nodes)) => nodes.iter().filter_map(pinned).collect(),
            Some(node) => pinned(node).into_iter().collect(),
            None => Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(pairs: &[(&'static str, KeyValue)]) -> Keys {
        pairs.iter().cloned().collect()
    }

    /// A place whose tokens carry no nets.
    fn barn() -> PlaceMeta {
        PlaceMeta::new("Barn".to_owned(), "()", TypeId::of::<()>())
    }

    fn accepts(filter: &Filter, keys: &Keys) -> bool {
        filter.resolve_in(&[], false).accepts(keys, &(), &barn())
    }

    /// The six comparisons, a whole number standing for a number with a
    /// fraction, and strings by code point.
    #[test]
    fn a_comparison_compares_a_key_with_its_value() {
        let parcel = keys(&[
            ("weight", 20.0.into()),
            ("zone", 7.into()),
            ("name", "Zoë".into()),
        ]);
        assert!(accepts(&Filter::at_most("weight", 20), &parcel));
        assert!(!accepts(&Filter::less_than("weight", 20.0), &parcel));
        assert!(accepts(&Filter::greater_than("weight", 19.5), &parcel));
        assert!(accepts(&Filter::at_least("zone", 7), &parcel));
        assert!(accepts(&Filter::equal("zone", 7), &parcel));
        assert!(accepts(&Filter::not_equal("zone", 8), &parcel));
        assert!(
            accepts(&Filter::greater_than("name", "Zoe"), &parcel),
            "ë after e"
        );
        assert!(
            !accepts(&Filter::equal("zone", "7"), &parcel),
            "a value of another kind is not equal"
        );
        assert!(
            accepts(&Filter::not_equal("zone", "7"), &parcel),
            "and so it is not equal"
        );
    }

    /// A whole number past 2^53 is compared as the number it is, not as the
    /// `f64` nearest to it.
    #[test]
    fn a_large_whole_number_compares_with_a_fraction_exactly() {
        use Ordering::{Equal, Greater, Less};
        let top = 9_007_199_254_740_992_i64;
        let end = 9_223_372_036_854_775_808.0;
        for (real, whole, stands) in [
            (top as f64, top + 1, Less),
            (top as f64, top, Equal),
            (top as f64, top - 1, Greater),
            ((top + 2) as f64, top + 1, Greater),
            (-top as f64, -top - 1, Greater),
            (end, i64::MAX, Greater),
            (-end, i64::MIN, Equal),
            (f64::INFINITY, i64::MAX, Greater),
            (2.5, 2, Greater),
            (-2.5, -2, Less),
            (-0.0, 0, Equal),
        ] {
            let (real, whole) = (KeyValue::Float(real), KeyValue::Int(whole));
            assert_eq!(order(&real, &whole), Some(stands), "{real} and {whole}");
            let turned = order(&whole, &real);
            assert_eq!(turned, Some(stands.reverse()), "{whole} and {real}");
        }
        assert_eq!(order(&f64::NAN.into(), &1.into()), None);
        let pallet = keys(&[("weight", (top as f64).into())]);
        assert!(accepts(&Filter::less_than("weight", top + 1), &pallet));
        assert!(!accepts(&Filter::at_least("weight", top + 1), &pallet));
    }

    /// A missing key is equal to nothing and has no order.
    #[test]
    fn a_missing_key_is_equal_to_nothing_and_has_no_order() {
        let none = keys(&[("zone", 7.into())]);
        assert!(!accepts(&Filter::equal("courier", "Ann"), &none));
        assert!(accepts(&Filter::not_equal("courier", "Ann"), &none));
        for order in [
            Filter::less_than("courier", "Ann"),
            Filter::at_most("courier", "Ann"),
            Filter::greater_than("courier", "Ann"),
            Filter::at_least("courier", "Ann"),
        ] {
            assert!(!accepts(&order, &none), "{order:?}");
        }
        assert!(!accepts(&Filter::one_of("courier", ["Ann", "Bo"]), &none));
        assert!(accepts(&Filter::absent("courier"), &none));
        assert!(!accepts(&Filter::present("courier"), &none));
        let ann = keys(&[("courier", "Ann".into())]);
        assert!(!accepts(&Filter::absent("courier"), &ann));
        assert!(accepts(&Filter::present("courier"), &ann));
        assert!(accepts(&Filter::one_of("courier", ["Ann", "Bo"]), &ann));
    }

    #[test]
    fn all_of_asks_every_filter() {
        let parcel = keys(&[("weight", 12.5.into()), ("courier", "Ann".into())]);
        let light_and_claimed =
            Filter::all_of([Filter::at_most("weight", 20.0), Filter::present("courier")]);
        assert!(accepts(&light_and_claimed, &parcel));
        let light_and_free =
            Filter::all_of([Filter::at_most("weight", 20.0), Filter::absent("courier")]);
        assert!(!accepts(&light_and_free, &parcel));
    }

    #[test]
    fn a_designer_s_filter_is_handed_the_token() {
        let even = Filter::function("even", |n: &u32| n.is_multiple_of(2));
        let none = Keys::default();
        assert!(even.resolve_in(&[], false).accepts(&none, &4_u32, &barn()));
        assert!(!even.resolve_in(&[], false).accepts(&none, &3_u32, &barn()));
        assert!(
            !even.resolve_in(&[], false).accepts(&none, &"four", &barn()),
            "a token of another type is not accepted"
        );
        assert_eq!(even.name(), "even");
        assert!(!even.is_standard());
        assert!(Filter::all_of([Filter::present("a")]).is_standard());
    }

    /// A filter over all is handed the tokens and returns the ones to use;
    /// what it returns is checked by address, and comes back in the order
    /// it was handed.
    #[test]
    fn a_filter_over_all_returns_the_tokens_to_use_in_the_order_handed() {
        let two_largest = FilterOverAll::new("two_largest", |tokens: &[&u32]| {
            let mut sorted = tokens.to_vec();
            sorted.sort_by(|a, b| b.cmp(a));
            sorted.truncate(2);
            sorted
        });
        let (a, b, c) = (3_u32, 9_u32, 5_u32);
        let handed: [&dyn Any; 3] = [&a, &b, &c];
        assert_eq!(two_largest.choose(&handed), [1, 2]);
    }

    #[test]
    #[should_panic(expected = "filter over all \"stranger\" returned a token it was not handed")]
    fn a_filter_over_all_that_returns_a_stranger_panics() {
        static STRANGER: u32 = 1;
        let stranger = FilterOverAll::new("stranger", |_: &[&u32]| vec![&STRANGER]);
        let a = 1_u32;
        stranger.choose(&[&a as &dyn Any]);
    }

    #[test]
    #[should_panic(expected = "filter over all \"twice\" returned one token twice")]
    fn a_filter_over_all_that_returns_a_token_twice_panics() {
        let twice = FilterOverAll::new("twice", |tokens: &[&u32]| vec![tokens[0], tokens[0]]);
        let (a, b) = (1_u32, 2_u32);
        twice.choose(&[&a as &dyn Any, &b]);
    }

    #[test]
    fn a_comparison_names_itself_as_the_wire_does() {
        for comparison in Comparison::ALL {
            assert_eq!(Comparison::named(comparison.name()), Some(comparison));
        }
        assert_eq!(Comparison::named("between"), None);
        assert!(Comparison::AtMost.orders() && !Comparison::NotEqual.orders());
    }

    #[test]
    fn a_query_covers_places_by_id_and_by_name_prefix() {
        let query = Query::new()
            .in_places([PlaceId(1), PlaceId(2)])
            .with_prefix("Plat");
        assert!(query.covers(PlaceId(1), "Platform@Depot"));
        assert!(!query.covers(PlaceId(0), "Platform@Depot"));
        assert!(!query.covers(PlaceId(2), "Depot"));
        assert!(Query::new().covers(PlaceId(9), "anything"));
    }
}
