//! The binding function: a designer's function on a transition that says
//! what a firing takes, before it starts.
//!
//! A transition's arcs declare the limits, and its binding function chooses
//! within them. It decides each input arc that takes, of a number or of
//! all, that it asks for as [`Candidates`]: it is handed every free token
//! the arc's filter accepts that no arc the engine picks chose, oldest
//! first, with the [`Level`] of the arc's place, and answers the tokens the
//! arc takes, exactly its number for an arc of a number. Two arcs it
//! decides on one place are handed the same candidates. With fewer
//! candidates than an arc of a number's number, or than an arc of all's `at
//! least`, it is not asked, and that choice of the engine's has no binding,
//! whether or not tokens in use would make up the number: no arc it decides
//! waits for a free token. The engine still picks the tokens of every other
//! arc by its search, and hands the function those it names as it hands a
//! guard; an output arc it names hands the level of its place, and a
//! parameter its value.
//!
//! What it is handed for each name it asks for is fixed by what the name is,
//! and checked when the net is built
//! ([`BuildError::BindingFunctionRefused`](crate::BuildError::BindingFunctionRefused)):
//!
//! | the name is | the binding function is handed |
//! |---|---|
//! | an input arc that takes, which it decides | `Candidates<'_, T>`, oldest first, with `.level()` |
//! | an input arc the engine picks, a take or a read | `&T`, or `&[&T]` for a list, as a guard is |
//! | a survey arc | `&[&T]`, what the engine's picks leave |
//! | an output arc | `&Level<i64>`, the level of its place |
//! | an arc at a [quantitative place](crate::NetBuilder::quantitative_place), input or output | `&AmountArc<Q>`, its number, its place's level and its limits |
//! | a parameter of the net | `&T` |
//!
//! It answers an `Option` of a tuple, one element for each name it gives, in
//! the order of its gives: for an arc it decides the tokens that arc takes, a
//! `Vec<&T>` of those it was handed for it, and for an amount that arcs of its
//! transition name an `i64` or an `f64`. `None` says that nothing can move. The
//! engine judges the answer against every limit and never cuts it.
//!
//! # Amounts
//!
//! An arc at a quantitative place may name its amount, with
//! [`take_named`](crate::QuantityRef::take_named) or
//! [`put_named`](crate::QuantityRef::put_named), and the binding function gives
//! every amount so named: arcs that name one amount move the same. It is handed
//! an [`AmountArc`](crate::AmountArc) for each arc there that it asks for, whose
//! level leaves out the amounts it gives. Below the least of an arc that moves
//! it, nothing can move; above a most, or past what a place allows, it holds the
//! transition back by that limit. A firing that would move nothing is no
//! binding. An amount that is not finite, or below 0, is the function's failure.
//!
//! Up to 1.0 of acid reacts at each firing. Its gas dissolves in proportion to
//! the room left in the water, and the rest escapes:
//!
//! ```
//! use petritype::drivers::{self, Limits, Mode};
//! use petritype::{AmountArc, BindingFunction, NetBuilder};
//!
//! /// The logic, and only a calculation: the engine does the moving.
//! fn share_by_room(acid: &AmountArc<f64>, water: &AmountArc<f64>) -> Option<(f64, f64, f64)> {
//!     let extent = acid.level.available.min(acid.at_most?);
//!     if extent <= 0.0 {
//!         return None; // nothing can move
//!     }
//!     let (room, capacity) = (water.level.room?, water.level.capacity?);
//!     let into_water = (extent * room / capacity).min(room);
//!     Some((extent, into_water, extent - into_water))
//! }
//!
//! let mut b = NetBuilder::new();
//! let acid = b.quantitative_place::<f64>("Acid");
//! let water = b.quantitative_place::<f64>("Dissolved");
//! let air = b.quantitative_place::<f64>("Escaped");
//! b.seed_amount(acid, 3.0);
//! b.capacity(water, 2.0);
//! b.transition_no_function("React")
//!     .amount_arc(acid.take_named("extent").at_most(1.0).named("acid"))
//!     .amount_arc(water.put_named("into_water").named("water"))
//!     .amount_arc(air.put_named("into_air").named("air"))
//!     .binding_function(BindingFunction::function(
//!         "share_by_room",
//!         ("acid", "water"),
//!         ("extent", "into_water", "into_air"),
//!         share_by_room,
//!     ));
//! let mut net = b.build()?;
//! drivers::run(&mut net, Mode::Sequential, Limits::default())?;
//! assert_eq!((net.level(water).amount, net.level(air).amount), (1.75, 1.25));
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! # How it is asked
//!
//! Its answer borrows what it was handed, so it is a function defined with
//! `fn`, whose signature ties the two together: a closure cannot say that
//! what it returns borrows its arguments, unless it is passed through a
//! function whose bound says so, such as
//! `fn deciding<F: for<'a> Fn(Candidates<'a, u32>) -> Option<(Vec<&'a u32>,)>>(f: F) -> F { f }`.
//!
//! It is asked within the search for a binding, once the engine has picked
//! the tokens of the arcs of a number, and its answer is judged there: an
//! arc given fewer than its `at least` is no binding, and an answer above an
//! arc's own [`at_most`](crate::ResetArc::at_most), or past a place's minimum
//! or room, holds the transition back by that limit. The answer is never
//! changed, but by [`cut_to_limits`](BindingFunction::cut_to_limits), which
//! cuts a designer's down to each arc's `at most`. Then
//! each arc of all it leaves to the default takes what fits beside its
//! answer, each survey arc reads what is left, the whole firing is judged
//! against its places' limits, and the guards that name an arc the engine
//! does not pick are asked; where anything refuses, the engine's next
//! choice is tried. It is asked once of what it is handed, and its answer
//! is kept with its transition's until what it reads changes: the tokens
//! of a place whose level it is handed, an output arc's place without a
//! capacity included, or what a firing took from one, landing; or a
//! parameter it names. One that reads what the net does not hold is
//! declared so
//! ([`reads_external_state`](crate::TransitionBuilder::reads_external_state)),
//! as a guard is, and asked again in each piece of work. A panic in
//! it, or an answer of a token it was not handed, of one token twice or of
//! another number of tokens than an arc of a number takes, is its failure:
//! a status tells it as
//! [`binding_failed`](crate::TransitionStatus::binding_failed), and a
//! fire, a step or a run panics with it, as with a guard's.
//!
//! A test asks a designer's of values made by hand, without a net:
//! [`Candidates::new`], [`Level::of`] and an [`AmountArc`](crate::AmountArc), whose
//! fields are public.
//!
//! Three standard binding functions decide arcs of all alone, and the
//! engine works their answers out, which always fit: each chooses among
//! the free tokens, oldest first, a token for one arc. What fits an arc is
//! what the default would let it take, its own `at most` included, beside
//! the other arcs' takes, an arc
//! it decides that has none yet counted at its least and an arc of all it
//! leaves to the default at its `at least`.
//! [`as_much_as_fits`](BindingFunction::as_much_as_fits) takes the most
//! that fits along one arc, or gives the one amount its transition's arcs name;
//! [`declaration_order`](BindingFunction::declaration_order)
//! takes as much as fits along each arc it decides in turn, leaving each
//! later one its least; [`even_shares`](BindingFunction::even_shares) gives
//! each its least, then one token at a time in turn to each that can take
//! more.
//!
//! ```
//! use petritype::{BindingFunction, Lent, NetBuilder, ResetArc};
//!
//! // Two arcs of all into one place with room for 5: each its least, 1,
//! // then a, b, a.
//! let mut b = NetBuilder::new();
//! let parts = b.place::<u32>("Parts");
//! let spares = b.place::<u32>("Spares");
//! let crate_ = b.place::<u32>("Crate");
//! b.capacity(crate_, 5);
//! b.seed(parts, [1, 2, 3]);
//! b.seed(spares, [4, 5, 6, 7]);
//! let pass = |tokens: Vec<Lent<u32>>| tokens.into_iter().map(Lent::pass_on).collect::<Vec<_>>();
//! b.transition(
//!     "Pack",
//!     (ResetArc::new(parts).at_least(1).named("a"), ResetArc::new(spares).at_least(1).named("b")),
//!     (crate_.named("from_a").passing_on("a"), crate_.named("from_b").passing_on("b")),
//!     move |a: Vec<Lent<u32>>, b: Vec<Lent<u32>>| (pass(a), pass(b)),
//! )
//! .inline()
//! .binding_function(BindingFunction::even_shares(&[]));
//! let mut net = b.build()?;
//!
//! net.fire(None)?;
//! let packed: Vec<u32> = net.tokens(crate_.id()).map(|(_, v)| *v.downcast_ref::<u32>().unwrap()).collect();
//! assert_eq!(packed, [1, 2, 3, 4, 5]);
//! assert_eq!(net.count(spares.id()), 2);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! A designer's:
//!
//! ```
//! use petritype::{BindingFunction, Candidates, NetBuilder, Lent, ResetArc};
//!
//! /// Two parcels at most, the heaviest first.
//! fn heaviest_two(parcels: Candidates<'_, u32>) -> Option<(Vec<&u32>,)> {
//!     let mut heaviest = parcels.to_vec(); // oldest first
//!     heaviest.sort_by(|a, b| b.cmp(a));
//!     heaviest.truncate(2);
//!     Some((heaviest,))
//! }
//!
//! let mut b = NetBuilder::new();
//! let shelf = b.place::<u32>("Shelf");
//! let van = b.place::<u32>("Van");
//! b.seed(shelf, [3, 9, 4, 9, 1]);
//! b.transition(
//!     "Load",
//!     (ResetArc::new(shelf).named("parcels"),),
//!     (van.named("van").passing_on("parcels"),),
//!     |parcels: Vec<Lent<u32>>| (parcels.into_iter().map(Lent::pass_on).collect::<Vec<_>>(),),
//! )
//! .inline()
//! .binding_function(BindingFunction::function(
//!     "heaviest_two",
//!     ("parcels",),
//!     ("parcels",),
//!     heaviest_two,
//! ));
//! let mut net = b.build()?;
//!
//! net.fire(None)?;
//! let loaded: Vec<u32> = net.tokens(van.id()).map(|(_, v)| *v.downcast_ref::<u32>().unwrap()).collect();
//! assert_eq!(loaded, [9, 9], "handed to the transition function oldest first");
//! assert_eq!(net.count(shelf.id()), 3);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

use std::any::{Any, TypeId};
use std::fmt;
use std::ops::Deref;
use std::sync::Arc;

use crate::arc::Count;
use crate::arity::for_each_arity;
use crate::builder::faults::OfArcs;
use crate::error::{BindingFunctionRefusal, LevelRefusal, LevelRefused};
use crate::filter::{FunctionId, Parameter};
use crate::ids::PlaceId;
use crate::net::arc_meta;
use crate::param::{ParamSlot, param_slot};
use crate::place::PlaceSlot;
use crate::quantity::{
    Quantity, QuantitySealed as _, Tolerances, above, larger, relative_contradiction, room,
    tolerances_contradiction,
};
use crate::sealed::{
    Answered, BindingAnswer, BindingArg, BindingArgs, BindingCall, BindingFnSealed, BindingGive,
    BindingHanded, BindingInput, ErasedBinding, ErasedBindingFn, Gives, GivesNames, Handed,
    LimitsOnTheArc,
};
use crate::transition::{Amount, OutputRule, TransitionSlot};

// ----- what it is handed --------------------------------------------------------

/// The level of a place, in numbers of one kind: whole numbers of tokens,
/// `Level<i64>`, at a place of tokens; at a
/// [quantitative place](crate::NetBuilder::quantitative_place) whole numbers
/// or reals, as the place's type is.
///
/// `amount`, `minimum` and `capacity` may be below 0, at a quantitative
/// place; no other figure may. Minus zero is kept as zero.
///
/// A binding function is handed it as the arcs the engine picks leave the
/// place: what they take there is gone from `amount`, and at a place with a
/// capacity the room the transition's output arcs of a fixed number reserve
/// there, a number or as many as an arc of a number takes, is counted as
/// `coming`. So `available` is the most the function may take there and
/// `room` the most it may send there, as far as the engine's own picks go.
/// At a place without a capacity nothing is coming. Within the enabling
/// degree, an earlier firing's tokens are out and its room is coming.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[non_exhaustive]
pub struct Level<Q> {
    /// What is present.
    pub amount: Q,
    /// What firings reserved, in flight or between tries took from it.
    pub out: Q,
    /// The room firings reserved there beyond what they took from it, 0 at a
    /// place without a capacity.
    pub coming: Q,
    /// Its minimum, 0 where none is declared.
    pub minimum: Q,
    /// Its capacity, `None` where none is declared.
    pub capacity: Option<Q>,
    /// What is present above the larger of its minimum and `reading`, 0
    /// where that is below 0.
    pub available: Q,
    /// Its capacity less what is present, out and coming, in that order, 0
    /// where that is below 0; `None` without a capacity.
    pub room: Option<Q>,
    /// The most that is being read there, `None` where nothing is, and
    /// always at a place of tokens, whose tokens in use are left out one by
    /// one.
    pub reading: Option<Q>,
    /// The place's
    /// [absolute tolerance](crate::NetBuilder::absolute_tolerance), `None` in
    /// whole numbers alone. Two amounts there that differ by no more than it,
    /// plus `relative_tolerance` times the largest number their comparison
    /// uses, are the same amount, for an amount asked that is larger than that.
    /// The other figures are the exact ones, not widened by the two.
    pub absolute_tolerance: Option<Q>,
    /// The place's
    /// [relative tolerance](crate::NetBuilder::relative_tolerance), a share,
    /// `None` in whole numbers alone.
    pub relative_tolerance: Option<Q>,
}

impl<Q: Quantity> Level<Q> {
    /// Begins a level of `amount` present, made by hand: what a test hands a
    /// binding function without a net ([`Candidates::new`]). Each other
    /// figure is a step named as its field is, and
    /// [`build`](LevelBuilder::build) checks them all.
    ///
    /// A syrup tank that holds 1.5 litres of at most 2.0, keeps 0.5 and is
    /// measured to 0.01:
    ///
    /// ```
    /// use petritype::{Level, LevelRefusal, LevelRefused};
    ///
    /// let syrup = Level::of(1.5).capacity(2.0).minimum(0.5).absolute_tolerance(0.01);
    /// let syrup = syrup.build().expect("its figures agree");
    /// assert_eq!((syrup.available, syrup.room), (1.0, Some(0.5)));
    ///
    /// // In whole numbers, as at a place of tokens, 1 more coming.
    /// let shelf = Level::of(3).coming(1).minimum(1).capacity(5).build()?;
    /// assert_eq!((shelf.available, shelf.room), (2, Some(1)));
    /// // A place that declares nothing.
    /// assert_eq!(Level::of(3).build()?.room, None);
    ///
    /// let refused = Level::of(6).capacity(5).build().unwrap_err();
    /// assert!(matches!(refused.reasons[..], [LevelRefusal::PresentOverCapacity { .. }]));
    /// # Ok::<(), LevelRefused>(())
    /// ```
    pub fn of(amount: Q) -> LevelBuilder<Q> {
        LevelBuilder {
            stated: Level {
                amount,
                out: Q::ZERO,
                coming: Q::ZERO,
                minimum: Q::ZERO,
                capacity: None,
                available: Q::ZERO,
                room: None,
                reading: None,
                absolute_tolerance: Q::TOLERANCES.map(|its| its.absolute),
                relative_tolerance: Q::TOLERANCES.map(|its| its.relative),
            },
            stated_available: None,
        }
    }

    /// Everything that contradicts itself among its figures, none for a level
    /// a place could have: first each figure refused for itself, in their
    /// order, then what the others contradict.
    ///
    /// A figure refused for itself judges no other; one that only disagrees
    /// with another does. A reason that follows from one told is left out:
    /// that present and out are over a capacity what is present alone is
    /// over, and that the tolerances do not fit between limits that contradict
    /// each other.
    pub(crate) fn contradictions(&self) -> Vec<LevelRefusal<Q>> {
        let mut found = Vec::new();
        // Each figure is `None` from here on where it is refused for itself,
        // and one a level may lack is `Some(None)` where it lacks it.
        let amount = fit_to_judge(&mut found, "amount", self.amount, true);
        let out = fit_to_judge(&mut found, "out", self.out, false);
        let coming = fit_to_judge(&mut found, "coming", self.coming, false);
        let minimum = fit_to_judge(&mut found, "minimum", self.minimum, true);
        let capacity = any_fit_to_judge(&mut found, "capacity", self.capacity, true);
        let available = fit_to_judge(&mut found, "available", self.available, false);
        let room = any_fit_to_judge(&mut found, "room", self.room, false);
        let reading = any_fit_to_judge(&mut found, "reading", self.reading, false);
        let absolute = self.absolute_tolerance;
        let absolute = any_fit_to_judge(&mut found, "absolute_tolerance", absolute, false);
        let relative = self.relative_tolerance;
        let relative = any_fit_to_judge(&mut found, "relative_tolerance", relative, false);

        let mut limits = None;
        if let (Some(minimum), Some(Some(capacity))) = (minimum, capacity) {
            if capacity < minimum {
                found.push(LevelRefusal::InvalidCapacity { capacity, minimum });
            } else {
                limits = Some((minimum, capacity));
            }
        }
        if let (Some(amount), Some(Some(capacity))) = (amount, capacity) {
            if amount > capacity {
                found.push(LevelRefusal::PresentOverCapacity { amount, capacity });
            } else if let Some(out) = out
                && Q::ADDS_EXACTLY
                && amount.reckoned() + out.reckoned() > capacity.reckoned()
            {
                found.push(LevelRefusal::OverCapacity {
                    amount,
                    out,
                    capacity,
                });
            }
        }
        if let (Some(coming), Some(None)) = (coming, capacity)
            && coming > Q::ZERO
        {
            found.push(LevelRefusal::ComingWithoutCapacity { coming });
        }
        let relative = relative.flatten();
        let unfit = relative.and_then(relative_contradiction);
        // Two that no one refuses alone, between limits that agree.
        let both = absolute.flatten().zip(relative).zip(limits);
        let too_large = || {
            let ((absolute, relative), (minimum, capacity)) = both?;
            tolerances_contradiction(minimum, capacity, Tolerances { absolute, relative })
        };
        found.extend(
            unfit
                .or_else(too_large)
                .and_then(LevelRefusal::of_a_tolerance),
        );
        if let (Some(available), Some(amount), Some(minimum), Some(reading)) =
            (available, amount, minimum, reading)
        {
            let expected = available_of(amount, minimum, reading);
            if available != expected {
                found.push(LevelRefusal::AvailableDiffers {
                    available,
                    amount,
                    minimum,
                    reading,
                    expected,
                });
            }
        }
        match (room, capacity) {
            (Some(Some(room)), Some(None)) => found.push(LevelRefusal::RoomDiffers {
                room: Some(room),
                expected: None,
            }),
            (Some(room), Some(Some(capacity))) => {
                if let (Some(amount), Some(out), Some(coming)) = (amount, out, coming) {
                    let expected = room_of(amount, out, coming, Some(capacity));
                    // What is out or coming is handed as the end of the range
                    // where it is more, and the room is then less than these
                    // figures leave. A tolerance may let a take bring what is
                    // present at a real place below the range, and the room is
                    // then more.
                    let less = out == Q::HIGHEST || coming == Q::HIGHEST;
                    let more = !Q::ADDS_EXACTLY && amount == Q::LOWEST;
                    let agrees = match (room, expected) {
                        (Some(room), Some(expected)) => {
                            room == expected || if room < expected { less } else { more }
                        }
                        (room, expected) => room == expected,
                    };
                    if !agrees {
                        found.push(LevelRefusal::RoomDiffers { room, expected });
                    }
                }
            }
            _ => {}
        }
        found
    }
}

/// `value`, for others to be judged by; `None`, and why among those `found`,
/// where it is no `figure` of a level whatever the others are.
fn fit_to_judge<Q: Quantity>(
    found: &mut Vec<LevelRefusal<Q>>,
    figure: &'static str,
    value: Q,
    may_be_below_0: bool,
) -> Option<Q> {
    if value.settled().is_none() {
        found.push(LevelRefusal::NotFinite { figure, value });
        return None;
    }
    if value < Q::ZERO && !may_be_below_0 {
        found.push(LevelRefusal::BelowZero { figure, value });
        return None;
    }
    Some(value)
}

/// [`fit_to_judge`] of a figure a level may lack, `Some(None)` where it does.
fn any_fit_to_judge<Q: Quantity>(
    found: &mut Vec<LevelRefusal<Q>>,
    figure: &'static str,
    value: Option<Q>,
    may_be_below_0: bool,
) -> Option<Option<Q>> {
    match value {
        None => Some(None),
        Some(value) => fit_to_judge(found, figure, value, may_be_below_0).map(Some),
    }
}

/// A [`Level`] being made by hand, begun by [`Level::of`]: a step for each
/// figure, in any order, and [`build`](LevelBuilder::build) at the end. A
/// figure stated twice is the last one stated.
#[derive(Debug, Clone, Copy)]
#[must_use = "a level is made by `build`"]
pub struct LevelBuilder<Q> {
    // No field has a step's name, or the compiler would answer a tolerance in
    // whole numbers with the private field and not with the step of reals.
    /// The figures stated, a room of `None` being left out; what is available
    /// is not read here.
    stated: Level<Q>,
    /// What is available, `None` where it is left out.
    stated_available: Option<Q>,
}

impl<Q: Quantity> LevelBuilder<Q> {
    /// [`Level::out`], what firings took from the place: 0 where left out.
    pub fn out(mut self, out: Q) -> Self {
        self.stated.out = out;
        self
    }

    /// [`Level::coming`], the room firings reserved there: 0 where left out.
    pub fn coming(mut self, coming: Q) -> Self {
        self.stated.coming = coming;
        self
    }

    /// [`Level::minimum`]: 0 where left out, as at a place that declares
    /// none.
    pub fn minimum(mut self, minimum: Q) -> Self {
        self.stated.minimum = minimum;
        self
    }

    /// [`Level::capacity`]: none where left out, as at a place that declares
    /// none.
    pub fn capacity(mut self, capacity: Q) -> Self {
        self.stated.capacity = Some(capacity);
        self
    }

    /// [`Level::available`], worked out from the other figures where left
    /// out: what is present above the larger of the minimum and what is being
    /// read, 0 where that is below 0. One stated must be that.
    pub fn available(mut self, available: Q) -> Self {
        self.stated_available = Some(available);
        self
    }

    /// [`Level::room`], worked out from the other figures where left out: the
    /// capacity less what is present, out and coming, in that order, 0 where
    /// that is below 0, and none without a capacity. One stated must be that,
    /// or may be less where what is out or coming is `i64::MAX`, which stands
    /// for all that is past it.
    pub fn room(mut self, room: Q) -> Self {
        self.stated.room = Some(room);
        self
    }

    /// [`Level::reading`], the most that is being read there: none where left
    /// out.
    pub fn reading(mut self, reading: Q) -> Self {
        self.stated.reading = Some(reading);
        self
    }

    /// The level of these figures.
    ///
    /// ```
    /// use petritype::{Level, LevelRefusal};
    ///
    /// // 6 present are too many, and leave 5 available above the 1 that stays.
    /// let refused = Level::of(6).capacity(4).minimum(1).available(6).build().unwrap_err();
    /// assert!(matches!(
    ///     refused.reasons[..],
    ///     [
    ///         LevelRefusal::PresentOverCapacity { .. },
    ///         LevelRefusal::AvailableDiffers { expected: 5, .. },
    ///     ]
    /// ));
    /// ```
    ///
    /// # Errors
    ///
    /// [`LevelRefused`] for figures that contradict each other, telling every
    /// reason, in this order: each figure that is not finite, or below 0
    /// where it may not be; a capacity below the minimum; more present than
    /// the capacity, or else, in whole numbers, more present and out;
    /// anything coming without a capacity; a relative tolerance that no place
    /// could declare, or two tolerances that no place of these limits could; and an
    /// [`available`](LevelBuilder::available) and a
    /// [`room`](LevelBuilder::room) stated that are not what the other
    /// figures leave. One worked out is never refused.
    ///
    /// A figure refused for itself, as one below 0 is, judges no other. The
    /// tolerances are not judged by limits that contradict each other.
    ///
    /// In reals what is present and out may add up to a rounding step past
    /// the capacity, so that sum is not judged.
    pub fn build(self) -> Result<Level<Q>, LevelRefused<Q>> {
        // As a place keeps them, minus zero as zero, before any is compared or
        // told; one that is no number stays, to be refused.
        let kept = |figure: Q| figure.settled().unwrap_or(figure);
        let any_kept = |figure: Option<Q>| figure.map(kept);
        let stated = Level {
            amount: kept(self.stated.amount),
            out: kept(self.stated.out),
            coming: kept(self.stated.coming),
            minimum: kept(self.stated.minimum),
            capacity: any_kept(self.stated.capacity),
            available: self.stated.available, // not read
            room: any_kept(self.stated.room),
            reading: any_kept(self.stated.reading),
            absolute_tolerance: any_kept(self.stated.absolute_tolerance),
            relative_tolerance: any_kept(self.stated.relative_tolerance),
        };
        let Level {
            amount,
            out,
            coming,
            minimum,
            capacity,
            room,
            reading,
            ..
        } = stated;
        // One worked out from a figure that is no number would be none either,
        // and refused beside it: 0 stands for it, which then judges nothing.
        let worked_out = |figure: Q| figure.settled().map_or(Q::ZERO, |_| figure);
        let level = Level {
            available: any_kept(self.stated_available)
                .unwrap_or_else(|| worked_out(available_of(amount, minimum, reading))),
            room: room.or_else(|| room_of(amount, out, coming, capacity).map(worked_out)),
            ..stated
        };
        let reasons = level.contradictions();
        if reasons.is_empty() {
            Ok(level)
        } else {
            Err(LevelRefused { reasons })
        }
    }
}

impl LevelBuilder<f64> {
    /// [`Level::absolute_tolerance`]: 0 where left out, as at a place that
    /// declares none. Only a level in reals has one.
    pub fn absolute_tolerance(mut self, tolerance: f64) -> Self {
        self.stated.absolute_tolerance = Some(tolerance);
        self
    }

    /// [`Level::relative_tolerance`]: 1e-9 where left out, as at a place that
    /// declares none. Only a level in reals has one.
    pub fn relative_tolerance(mut self, tolerance: f64) -> Self {
        self.stated.relative_tolerance = Some(tolerance);
        self
    }
}

/// What is present above the larger of the minimum and what is being read.
pub(crate) fn available_of<Q: Quantity>(amount: Q, minimum: Q, reading: Option<Q>) -> Q {
    above(
        amount.reckoned(),
        reading.map_or(minimum, |read| larger(minimum, read)),
    )
}

/// The capacity less what is present, out and coming; `None` without one.
pub(crate) fn room_of<Q: Quantity>(amount: Q, out: Q, coming: Q, capacity: Option<Q>) -> Option<Q> {
    let left = |capacity| {
        room(
            capacity,
            amount.reckoned(),
            out.reckoned(),
            coming.reckoned(),
        )
    };
    capacity.map(left)
}

/// What a binding function is handed for an arc it decides: every free
/// token the arc's filter accepts that no arc the engine picks chose,
/// oldest first, as a slice it derefs to, and the [`Level`] of the arc's
/// place ([`level`](Candidates::level)). None is in use, none is set aside
/// for an earlier firing in the enabling degree, and on an arc that reaches
/// none is a token whose net lacks the room.
///
/// The function answers some of these for the arc, each once, as
/// references it was handed: `parcels.to_vec()` gives them all, oldest
/// first. The transition function is handed them oldest first, whatever
/// the order answered.
pub struct Candidates<'a, T> {
    tokens: &'a [&'a T],
    level: &'a Level<i64>,
    /// The least one firing moves through the arc
    /// ([`ResetArc::at_least`](crate::ResetArc::at_least)), a net parameter as
    /// its value: with fewer, nothing can move. 0 where it declares none, as
    /// an arc of a number does.
    pub at_least: u32,
    /// The most one firing moves through the arc
    /// ([`ResetArc::at_most`](crate::ResetArc::at_most)), a net parameter as its
    /// value: with more the transition is held back. `None` where it declares
    /// none, as an arc of a number does.
    pub at_most: Option<u32>,
}

impl<'a, T> Candidates<'a, T> {
    /// The candidates `tokens`, oldest first, of an arc whose place has the
    /// level `level`: what a test hands a binding function without a net.
    ///
    /// ```
    /// use petritype::{Candidates, Level};
    ///
    /// /// As many boxes as the shelf has room for, the heaviest first.
    /// fn fill<'a>(boxes: Candidates<'a, u32>, shelf: &Level<i64>) -> Option<(Vec<&'a u32>,)> {
    ///     let mut heaviest = boxes.to_vec(); // oldest first
    ///     heaviest.sort_by(|a, b| b.cmp(a));
    ///     heaviest.truncate(usize::try_from(shelf.room?).ok()?);
    ///     (!heaviest.is_empty()).then_some((heaviest,))
    /// }
    ///
    /// // Four boxes in a place without a capacity, and a shelf for 5 that
    /// // holds 3.
    /// let floor = Level::of(4).build()?;
    /// let shelf = Level::of(3).capacity(5).build()?;
    /// let boxes = Candidates::new(&[&3, &9, &4, &9], &floor);
    /// assert_eq!(fill(boxes, &shelf), Some((vec![&9, &9],)));
    ///
    /// let full = Level::of(5).capacity(5).build()?;
    /// assert_eq!(fill(boxes, &full), None, "nothing can move");
    /// # Ok::<(), petritype::LevelRefused>(())
    /// ```
    pub fn new(tokens: &'a [&'a T], level: &'a Level<i64>) -> Candidates<'a, T> {
        Candidates {
            tokens,
            level,
            at_least: 0,
            at_most: None,
        }
    }

    /// The level of the arc's place, as the arcs the engine picks leave it.
    pub fn level(&self) -> &'a Level<i64> {
        self.level
    }
}

impl<'a, T> Deref for Candidates<'a, T> {
    type Target = [&'a T];

    fn deref(&self) -> &[&'a T] {
        self.tokens
    }
}

impl<'a, T> IntoIterator for Candidates<'a, T> {
    type Item = &'a T;
    type IntoIter = std::iter::Copied<std::slice::Iter<'a, &'a T>>;

    /// The candidates, oldest first.
    fn into_iter(self) -> Self::IntoIter {
        self.tokens.iter().copied()
    }
}

impl<T> Clone for Candidates<'_, T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for Candidates<'_, T> {}

impl<T: fmt::Debug> fmt::Debug for Candidates<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Candidates")
            .field("tokens", &self.tokens)
            .field("level", self.level)
            .field("at_least", &self.at_least)
            .field("at_most", &self.at_most)
            .finish()
    }
}

// ----- the function -------------------------------------------------------------

/// A transition's binding function, given with
/// [`TransitionBuilder::binding_function`](crate::TransitionBuilder::binding_function):
/// a designer's ([`function`](BindingFunction::function)), or one of the
/// three standard ones, which the engine works out
/// ([`as_much_as_fits`](BindingFunction::as_much_as_fits),
/// [`declaration_order`](BindingFunction::declaration_order),
/// [`even_shares`](BindingFunction::even_shares)). See the
/// [module](crate::binding_function) for what it is handed and answers.
#[derive(Clone)]
pub struct BindingFunction {
    /// A designer's name for it, or a standard one's.
    name: String,
    /// The names it asks for, in the order of the function's arguments; none
    /// for a standard one.
    asks: Vec<String>,
    /// The arcs it gives, in the order of its answer's elements; none for
    /// a standard one.
    gives: Vec<String>,
    /// What each argument of the function is, beside
    /// [`asks`](BindingFunction::asks).
    handed: Vec<BindingHanded>,
    /// What each element of its answer holds, beside
    /// [`gives`](BindingFunction::gives).
    given: Vec<Gives>,
    /// The type of the function itself: what tells two functions under one
    /// name apart, which a build refuses.
    function: TypeId,
    /// Whether the function captures nothing, so that its type alone says
    /// which function it is.
    captures_nothing: bool,
    /// Whether a designer's answer is cut to its arcs' limits
    /// ([`cut_to_limits`](BindingFunction::cut_to_limits)).
    cut: bool,
    /// A designer's function, erased; `None` for a standard one.
    call: Option<Arc<ErasedBindingFn>>,
    /// What a standard one decides and how; `None` for a designer's.
    standard: Option<Standard>,
}

impl BindingFunction {
    /// A designer's binding function: `f`, named `name`, handed what `asks`
    /// names, in that order, and answering the tokens of each arc and each amount
    /// `gives` names, in that order, or `None` where nothing can move.
    ///
    /// `asks` is a tuple of names, each an input arc of the transition it
    /// is given to, an output arc of it, or a parameter of the net,
    /// `("parcels", "van", "most")`, and `("parcels",)` for one; `f` takes
    /// one argument per name, in the same order, and each argument's type
    /// says what it is ([module](crate::binding_function)): an input arc
    /// that takes, of a number or of all, that it takes as
    /// `Candidates<'_, T>` is one it decides. `gives` names the arcs it
    /// decides, and `f` answers `Option` of a tuple of one `Vec<&T>` per
    /// name, `()` where it gives none: exactly its number of tokens for an
    /// arc of a number. It names there too each amount that arcs of its transition
    /// name, and answers an `i64` or an `f64` for it
    /// ([amounts](crate::binding_function#amounts)).
    ///
    /// The name is what the wire and a drawing show of it, and one name
    /// stands for one function in a net, among its filters, guards,
    /// priorities, selector, timings, placement functions and binding
    /// functions ([`BuildError::DuplicateFunctionName`](crate::BuildError::DuplicateFunctionName)).
    /// It is asked as a question, which changes no net and gives the same
    /// answer for the same inputs. A panic in it, or an answer of a token
    /// it was not handed, of one token twice or of another number than an
    /// arc of a number takes, goes on to the caller of whatever asked it,
    /// as a guard's panic does.
    pub fn function<Names, Gives, Args, Answer, F>(
        name: impl Into<String>,
        asks: Names,
        gives: Gives,
        f: F,
    ) -> BindingFunction
    where
        F: BindingFn<Names, Gives, Args, Answer> + 'static,
    {
        let ErasedBinding {
            asks,
            gives,
            handed,
            given,
            call,
        } = BindingFnSealed::erase(f, asks, gives);
        BindingFunction {
            name: name.into(),
            asks,
            gives,
            handed,
            given,
            function: TypeId::of::<F>(),
            captures_nothing: size_of::<F>() == 0,
            cut: false,
            call: Some(call),
            standard: None,
        }
    }

    /// The standard binding function "cut to limits", which wraps a
    /// designer's: it asks `f`, once, and cuts its answer down to the
    /// [`at_most`](crate::ResetArc::at_most) of each arc it decides, keeping
    /// the first tokens of the answer in the order `f` gave them. It is given
    /// what [`function`](BindingFunction::function) is. An arc given fewer than
    /// its [`at_least`](crate::ResetArc::at_least) is still no binding, and the
    /// places' limits still judge what is left. An amount it gives is cut down to
    /// the smallest most of the arcs that name it. The whole answer is judged
    /// before it is cut: one that names a token `f` was not handed is its
    /// failure, wherever it stands.
    ///
    /// The wire and a drawing show both names, `cut_to_limits` and `name`,
    /// which stands for `f` in the net as it would for a function given alone.
    ///
    /// ```
    /// use petritype::{BindingFunction, Candidates, Launch, Lent, NetBuilder, ResetArc};
    ///
    /// fn heaviest_first(cases: Candidates<'_, u32>) -> Option<(Vec<&u32>,)> {
    ///     let mut cases = cases.to_vec();
    ///     cases.sort_unstable_by(|one, other| other.cmp(one));
    ///     Some((cases,))
    /// }
    ///
    /// let mut b = NetBuilder::new();
    /// let shelf = b.place::<u32>("Shelf");
    /// b.seed(shelf, [3, 9, 4, 8]);
    /// b.transition(
    ///     "Load",
    ///     (ResetArc::new(shelf).at_most(2).named("cases"),),
    ///     (),
    ///     |cases: Vec<Lent<u32>>| assert_eq!((*cases[0], *cases[1]), (9, 8)),
    /// )
    /// .binding_function(BindingFunction::cut_to_limits(
    ///     "heaviest_first",
    ///     ("cases",),
    ///     ("cases",),
    ///     heaviest_first,
    /// ));
    /// let mut net = b.build()?;
    /// net.fire_with(None, Launch::WAIT)?;
    /// assert_eq!(net.count(shelf.id()), 2);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn cut_to_limits<Names, Gives, Args, Answer, F>(
        name: impl Into<String>,
        asks: Names,
        gives: Gives,
        f: F,
    ) -> BindingFunction
    where
        F: BindingFn<Names, Gives, Args, Answer> + 'static,
    {
        BindingFunction {
            cut: true,
            ..BindingFunction::function(name, asks, gives, f)
        }
    }

    /// The standard binding function "as much as fits", which decides one
    /// input arc of all, the one named `name`: it takes the most there that fits, oldest
    /// first, within the arc's own limits
    /// ([`at_least`](crate::ResetArc::at_least),
    /// [`at_most`](crate::ResetArc::at_most)), and says that nothing can move
    /// where that is below its least. Every other arc of all of its transition
    /// takes the default, after it. It chooses among the free tokens, so it
    /// takes what the default would, but never waits for a token in use.
    ///
    /// Or `name` is that of the one amount its transition's arcs name, at
    /// quantitative places ([`take_named`](crate::QuantityRef::take_named)): it
    /// gives the largest that fits at every arc that names it, no more than any of
    /// their mosts, and says that nothing can move where that is below one of their
    /// leasts. It gives 0 where the most there is to move is too small to change the
    /// number of one of the places, unless the transition takes a fixed amount
    /// there too. A net in which nothing bounds the amount, or whose transition names
    /// another beside it, is refused when it is built.
    ///
    /// ```
    /// use petritype::{BindingFunction, NetBuilder};
    ///
    /// let mut b = NetBuilder::new();
    /// let keg = b.quantitative_place::<f64>("Keg");
    /// b.seed_amount(keg, 1.25);
    /// let glass = b.quantitative_place::<f64>("Glass");
    /// b.capacity(glass, 0.5);
    /// b.transition_no_function("Fill")
    ///     .amount_arc(keg.take_named("pour").named("beer"))
    ///     .amount_arc(glass.put_named("pour").named("glass"))
    ///     .binding_function(BindingFunction::as_much_as_fits("pour"));
    /// let mut net = b.build()?;
    /// net.fire(None)?;
    /// assert_eq!((net.level(keg).amount, net.level(glass).amount), (0.75, 0.5));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// What fits is what the default would let the arc take
    /// (`rules/places.md` 11) beside the other arcs' takes: no more than its
    /// own most, than leaves its place's minimum, and than the room in each
    /// place with a capacity that output arcs following it feed, an arc of all
    /// left to the default counted at its `at least`.
    pub fn as_much_as_fits(name: impl Into<String>) -> BindingFunction {
        BindingFunction::standard(StandardKind::AsMuchAsFits, vec![name.into()])
    }

    /// The standard binding function "declaration order", which decides
    /// the input arcs of all named in `arcs`, every one of its
    /// transition's where none is named: in the order the transition
    /// declares them, whatever the order they are named in, each takes as
    /// much as fits, up to its own most, oldest first, leaving each later one
    /// its least of the room and of the tokens they share. Nothing can move where one cannot
    /// take its least.
    pub fn declaration_order(arcs: &[&str]) -> BindingFunction {
        BindingFunction::standard(StandardKind::DeclarationOrder, owned(arcs))
    }

    /// The standard binding function "even shares", which decides the
    /// input arcs of all named in `arcs`, every one of its transition's
    /// where none is named: each first gets its least, then each that can
    /// take more, up to its own most, gets one token more in turn, in the
    /// order the transition declares them, until none can, each arc's tokens oldest first.
    /// Nothing can move where the leasts do not fit.
    pub fn even_shares(arcs: &[&str]) -> BindingFunction {
        BindingFunction::standard(StandardKind::EvenShares, owned(arcs))
    }

    /// The standard binding function `kind`, named after it, which names `arcs`.
    fn standard(kind: StandardKind, arcs: Vec<String>) -> BindingFunction {
        BindingFunction {
            name: kind.name().to_owned(),
            asks: Vec::new(),
            gives: Vec::new(),
            handed: Vec::new(),
            given: Vec::new(),
            function: TypeId::of::<Standard>(),
            captures_nothing: true,
            cut: false,
            call: None,
            standard: Some(Standard { kind, arcs }),
        }
    }

    /// What it asks for `name` as, `None` where it does not.
    pub(crate) fn asks_as(&self, name: &str) -> Option<&BindingHanded> {
        let at = self.asks.iter().position(|asked| asked == name)?;
        Some(&self.handed[at])
    }

    /// What it gives for `name`, `None` where it does not name it among its
    /// gives.
    pub(crate) fn gives_for(&self, name: &str) -> Option<Gives> {
        let at = self.gives.iter().position(|given| given == name)?;
        Some(self.given[at])
    }

    /// The name "as much as fits" was given: an arc's, or an amount's.
    pub(crate) fn fits(&self) -> Option<&str> {
        let standard = self.standard.as_ref()?;
        (standard.kind == StandardKind::AsMuchAsFits).then(|| &*standard.arcs[0])
    }

    /// Whether it asks for `arc`, or, a standard one, decides it.
    pub(crate) fn names(&self, arc: &str) -> bool {
        let decided = self.standard.iter().flat_map(|standard| &standard.arcs);
        self.asks().iter().chain(decided).any(|name| name == arc)
    }

    /// Its name: a standard one's is `as_much_as_fits`,
    /// `declaration_order`, `even_shares` or `cut_to_limits`, whose
    /// [`info`](BindingFunction::info) names the function it cuts.
    pub fn name(&self) -> &str {
        if self.cut { CUT_TO_LIMITS } else { &self.name }
    }

    /// The name of the designer's function, whether or not its answer is cut,
    /// or a standard one's: what a refusal and a failure name.
    pub(crate) fn own_name(&self) -> &str {
        &self.name
    }

    /// Whether its answer is cut to its arcs' limits.
    pub(crate) fn cuts(&self) -> bool {
        self.cut
    }

    /// The input arcs, output arcs and parameters it asks for, by name, in
    /// the order of the function's arguments; none for a standard one.
    pub fn asks(&self) -> &[String] {
        &self.asks
    }

    /// The arcs it gives the tokens of and the amounts it gives, by name, in the
    /// order of its answer's elements; none for a standard one.
    pub fn gives(&self) -> &[String] {
        &self.gives
    }

    /// What the binding function is, with its members as declared: what a
    /// reader of the net's definition, a wire or a drawing, writes it
    /// from. A standard one with the arcs it names, as named, and the
    /// least and most of `as_much_as_fits` where given, each a number or a
    /// net parameter by its name; a designer's by its name. Which arcs of
    /// its transition it decides, a net tells:
    /// [`TransitionInfo::chosen_by_binding_function`](crate::TransitionInfo::chosen_by_binding_function).
    ///
    /// ```
    /// use petritype::{BindingFunction, BindingFunctionInfo};
    ///
    /// let fits = BindingFunction::as_much_as_fits("parcels");
    /// assert_eq!(fits.info(), BindingFunctionInfo::AsMuchAsFits { arc: "parcels" });
    /// let shares = BindingFunction::even_shares(&[]);
    /// assert_eq!(shares.info(), BindingFunctionInfo::EvenShares { arcs: &[] });
    /// ```
    pub fn info(&self) -> BindingFunctionInfo<'_> {
        let Some(standard) = &self.standard else {
            let name = &self.name;
            return if self.cut {
                BindingFunctionInfo::CutToLimits { cuts: name }
            } else {
                BindingFunctionInfo::Function { name }
            };
        };
        match standard.kind {
            // Made with its one arc.
            StandardKind::AsMuchAsFits => BindingFunctionInfo::AsMuchAsFits {
                arc: &standard.arcs[0],
            },
            StandardKind::DeclarationOrder => BindingFunctionInfo::DeclarationOrder {
                arcs: &standard.arcs,
            },
            StandardKind::EvenShares => BindingFunctionInfo::EvenShares {
                arcs: &standard.arcs,
            },
        }
    }

    /// The type of the function itself, which tells two functions under
    /// one name apart.
    pub(crate) fn type_id(&self) -> TypeId {
        self.function
    }

    /// Which function it is; `None` for a standard one, which is worked out
    /// and never asked.
    pub(crate) fn id(&self) -> Option<FunctionId> {
        let call = self.call.as_ref()?;
        Some(FunctionId::of(self.function, self.captures_nothing, call))
    }

    /// Whether it is one of the standard binding functions, which has no
    /// function of its own.
    pub(crate) fn is_standard(&self) -> bool {
        self.standard.is_some()
    }

    /// Asks it of these inputs, one per name it asks for, in that order:
    /// `None` where it says nothing can move, else what it answered for each
    /// name it gives, in the order of its gives.
    pub(crate) fn ask(&self, inputs: &[BindingInput<'_>]) -> Option<Vec<Answered>> {
        let call = self
            .call
            .as_ref()
            .expect("a standard binding function is worked out, never asked");
        call(inputs)
    }
}

impl fmt::Debug for BindingFunction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut debug = f.debug_struct("BindingFunction");
        debug.field("name", &self.name());
        if self.cut {
            debug.field("cuts", &self.name);
        }
        match &self.standard {
            Some(standard) => debug.field("arcs", &standard.arcs),
            None => debug.field("asks", &self.asks).field("gives", &self.gives),
        };
        debug.finish_non_exhaustive()
    }
}

/// Two are equal when they have the same name, and, standard, name the same
/// arcs: the name is what the wire carries, and
/// a net holds one designer's function under a name.
impl PartialEq for BindingFunction {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name && self.cut == other.cut && self.standard == other.standard
    }
}

impl Eq for BindingFunction {}

/// What a [`BindingFunction`] is, as [`BindingFunction::info`] reads it: one
/// of the three standard ones with its members as declared, or a
/// designer's by its name.
///
/// `#[non_exhaustive]`: match with a `_` arm.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum BindingFunctionInfo<'a> {
    /// [`BindingFunction::as_much_as_fits`].
    AsMuchAsFits {
        /// The arc of all it decides, or the amount it gives, as named.
        arc: &'a str,
    },
    /// [`BindingFunction::declaration_order`].
    DeclarationOrder {
        /// The arcs of all it names, as named, in the order named; none
        /// where it decides every arc of all of its transition.
        arcs: &'a [String],
    },
    /// [`BindingFunction::even_shares`].
    EvenShares {
        /// The arcs of all it names, as named, in the order named; none
        /// where it decides every arc of all of its transition.
        arcs: &'a [String],
    },
    /// [`BindingFunction::cut_to_limits`].
    CutToLimits {
        /// The name of the designer's function whose answer it cuts.
        cuts: &'a str,
    },
    /// [`BindingFunction::function`]: a designer's function.
    Function {
        /// Its name.
        name: &'a str,
    },
}

// ----- the standard ones ------------------------------------------------------------

/// `least` and `most`, which "as much as fits" once had, each refused when the
/// program compiles (`LimitsOnTheArc` has no implementor). Here so that the
/// refusal says where the limits are declared, where a missing method would say
/// nothing.
#[doc(hidden)]
impl BindingFunction {
    pub fn least<L>(self, _least: L) -> Self
    where
        L: LimitsOnTheArc,
    {
        self
    }

    pub fn most<L>(self, _most: L) -> Self
    where
        L: LimitsOnTheArc,
    {
        self
    }
}

/// `names`, each its own.
fn owned(names: &[&str]) -> Vec<String> {
    names.iter().map(|&name| name.to_owned()).collect()
}

/// A limit an arc declares, its least or its most: a number, or the net
/// parameter of this name, of the same type, as it stands.
///
/// `N` is the type of the number: a `u32` of an arc that takes all tokens
/// ([`ResetArc::at_least`](crate::ResetArc::at_least),
/// [`ResetArc::at_most`](crate::ResetArc::at_most)), and at a
/// [quantitative place](crate::NetBuilder::quantitative_place) that of the
/// place, `i64` or `f64`.
///
/// Made from such a number by `From`, and from a [`Parameter`].
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum BindingBound<N = u32> {
    /// A fixed number.
    Number(N),
    /// The current value of the net parameter of this name.
    Parameter(String),
}

impl<N> BindingBound<N> {
    /// The parameter it is read from.
    pub(crate) fn parameter(&self) -> Option<&str> {
        match self {
            BindingBound::Parameter(name) => Some(name),
            BindingBound::Number(_) => None,
        }
    }

    /// The same limit, its number as `number` makes it.
    pub(crate) fn map<M>(self, number: impl FnOnce(N) -> M) -> BindingBound<M> {
        match self {
            BindingBound::Number(limit) => BindingBound::Number(number(limit)),
            BindingBound::Parameter(name) => BindingBound::Parameter(name),
        }
    }
}

impl From<u32> for BindingBound {
    fn from(number: u32) -> BindingBound {
        BindingBound::Number(number)
    }
}

impl From<i64> for BindingBound<i64> {
    fn from(number: i64) -> BindingBound<i64> {
        BindingBound::Number(number)
    }
}

impl From<f64> for BindingBound<f64> {
    fn from(number: f64) -> BindingBound<f64> {
        BindingBound::Number(number)
    }
}

impl<N> From<Parameter> for BindingBound<N> {
    fn from(parameter: Parameter) -> BindingBound<N> {
        BindingBound::Parameter(parameter.name().to_owned())
    }
}

/// The name of [`BindingFunction::cut_to_limits`].
pub(crate) const CUT_TO_LIMITS: &str = "cut_to_limits";

/// Which standard binding function one is, of those the engine works out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StandardKind {
    AsMuchAsFits,
    DeclarationOrder,
    EvenShares,
}

impl StandardKind {
    /// Its name.
    pub(crate) fn name(self) -> &'static str {
        match self {
            StandardKind::AsMuchAsFits => "as_much_as_fits",
            StandardKind::DeclarationOrder => "declaration_order",
            StandardKind::EvenShares => "even_shares",
        }
    }
}

/// A standard binding function as declared: its kind and the arcs it names,
/// as named, none meaning every arc of all of its transition.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Standard {
    pub(crate) kind: StandardKind,
    pub(crate) arcs: Vec<String>,
}

// ----- what a build reads -------------------------------------------------------

/// What one name a binding function asks for is, found when the net was
/// built.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Asked {
    /// An input arc the engine picks, a take or a read of a number, or a
    /// survey arc, by its index among the transition's input arcs: handed
    /// as a guard is handed it.
    Arc(usize),
    /// An input arc it decides, by its index: handed its candidates.
    Decided(usize),
    /// An output arc, by its index among the transition's output arcs:
    /// handed the level of its place.
    Level(usize),
    /// An arc at a quantitative place, by its index among the transition's arcs of
    /// amounts: handed as an [`AmountArc`](crate::AmountArc).
    Amount(usize),
    /// A parameter of the net, by its name.
    Param(String),
}

/// What one name a binding function gives is, found when the net was built.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GivenFor {
    /// An arc it decides, by the position among its names of the arc's
    /// candidates.
    Tokens(usize),
    /// An amount, by its index among those its transition's arcs name.
    Amount(usize),
}

/// The binding function of a transition with each name it asks for found
/// when the net was built: what the search asks.
#[derive(Clone, Debug)]
pub(crate) struct Checked {
    /// What each name it asks for is, in the order of its names; none for
    /// a standard one.
    pub(crate) inputs: Vec<Asked>,
    /// The input arcs it decides, by index, in declaration order.
    pub(crate) decides: Vec<usize>,
    /// What each name it gives is, in the order of its gives; none for a
    /// standard one.
    pub(crate) gives: Vec<GivenFor>,
    /// A standard one as declared, which the engine works out; `None` for
    /// a designer's.
    pub(crate) standard: Option<Standard>,
}

/// The binding function of `transition`, each name it asks for found among
/// its arcs and the net's parameters and checked against what that name
/// hands it, and what it gives checked against the arcs it decides: an
/// input arc it takes as candidates is one it decides. `None` for a
/// transition with none. `reach_rules` are its arcs' reach entries, as the
/// build resolved them.
///
/// # Errors
///
/// Every [`BindingFunctionRefusal`], in the order its documentation gives, each
/// with the arcs it is of; of each name it asks for the first. A binding function
/// on a transition that fires in batches is refused with its batch
/// ([`refused_on_batch`]).
pub(crate) fn check(
    transition: &TransitionSlot,
    places: &[PlaceSlot],
    params: &[ParamSlot],
    reach_rules: &[Vec<OutputRule>],
) -> Result<Option<Box<Checked>>, OfArcs<BindingFunctionRefusal>> {
    use BindingFunctionRefusal as R;
    let Some(function) = transition.binding_function.as_ref() else {
        return Ok(None);
    };
    if let Some(standard) = &function.standard {
        return check_standard(transition, standard, reach_rules)
            .map(|checked| Some(Box::new(checked)));
    }
    let named = || function.name.clone();
    if function.asks.is_empty() {
        let function = named();
        return Err(vec![(Vec::new(), R::HandedNothing { function })]);
    }
    let mut refused: OfArcs<R> = Vec::new();
    let asks = &function.asks;
    let before = |at: usize| asks[..at].iter().filter(|name| **name == asks[at]).count();
    for at in (0..asks.len()).filter(|&at| before(at) == 1) {
        let (function, name) = (named(), asks[at].clone());
        refused.push((Vec::new(), R::AskedTwice { function, name }));
    }
    let meta = |place: PlaceId| arc_meta(places, place);
    // The names it asks for as candidates: the arcs it decides, where they
    // are input arcs that take.
    let decided_names: Vec<&String> = function
        .asks
        .iter()
        .zip(&function.handed)
        .filter(|(_, handed)| handed.candidates)
        .map(|(name, _)| name)
        .collect();
    let one = |name: &String, handed: &BindingHanded| {
        let input = transition.input_names.iter().position(|arc| arc == name);
        let output = transition.output_names.iter().position(|arc| arc == name);
        let param = param_slot(params, name);
        let candidates = handed.candidates;
        let (asked, hands) = match (input, output) {
            (None, None) => {
                let amounts = transition.amounts.as_deref();
                if amounts.is_some_and(|amounts| amounts.inhibits(name)) {
                    return Err(R::AsksForInhibitor {
                        function: named(),
                        arc: name.clone(),
                        as_candidates: candidates,
                    });
                }
                // What it is handed there is judged with the arc (`amount_arcs`).
                if let Some((arc, _)) = amounts.and_then(|all| all.asked_by_binding(name)) {
                    return Ok(Asked::Amount(arc));
                }
                if amounts.is_some_and(|amounts| amounts.asked_as_given(name).is_some()) {
                    return Err(R::AsksForItsAmount {
                        function: named(),
                        name: name.clone(),
                    });
                }
                let Some(param) = param else {
                    return Err(R::NoSuchInput {
                        function: named(),
                        name: name.clone(),
                    });
                };
                if candidates {
                    return Err(R::CandidatesOfParameter {
                        function: named(),
                        name: name.clone(),
                    });
                }
                (
                    Asked::Param(name.clone()),
                    one(param.type_id, param.type_name),
                )
            }
            (None, Some(arc)) => {
                let into = meta(transition.outputs[arc]).name.clone();
                if param.is_some() {
                    return Err(R::OutputAndParameter {
                        function: named(),
                        name: name.clone(),
                        into,
                    });
                }
                if candidates {
                    return Err(R::CandidatesOfOutput {
                        function: named(),
                        arc: name.clone(),
                        into,
                    });
                }
                (
                    Asked::Level(arc),
                    one(
                        TypeId::of::<Level<i64>>(),
                        std::any::type_name::<Level<i64>>(),
                    ),
                )
            }
            (Some(arc), output) => {
                let (place, kind) = transition.inputs[arc];
                if let Some(output) = output
                    && transition.outputs[output] != place
                {
                    return Err(R::InputAndOutput {
                        function: named(),
                        name: name.clone(),
                        from: meta(place).name.clone(),
                        into: meta(transition.outputs[output]).name.clone(),
                    });
                }
                let held = Handed {
                    list: !kind.gives_one(),
                    type_id: meta(place).type_id,
                    type_name: meta(place).type_name,
                };
                if kind.inhibits() {
                    return Err(R::AsksForInhibitor {
                        function: named(),
                        arc: name.clone(),
                        as_candidates: candidates,
                    });
                }
                let survey = matches!(kind.count, Count::All { .. });
                if !kind.consumes() {
                    if candidates {
                        return Err(R::CandidatesOfRead {
                            function: named(),
                            arc: name.clone(),
                            survey,
                        });
                    }
                    // A survey reads what the takes on its place leave: an
                    // arc of all's, or one the function picks the tokens of.
                    if survey && let Some(takes) = taking_at(transition, place, &decided_names) {
                        return Err(R::SurveyBesideTake {
                            function: named(),
                            arc: name.clone(),
                            place: meta(place).name.clone(),
                            takes: transition.input_names[takes].clone(),
                            picks: !transition.inputs[takes].1.takes_every(),
                        });
                    }
                    (
                        Asked::Arc(arc),
                        BindingHanded {
                            candidates,
                            handed: held,
                        },
                    )
                } else if kind.count.weight().is_some() {
                    // An arc of a number: the function picks its tokens
                    // where it takes them as candidates, a list whatever the
                    // arc hands the transition function; the engine
                    // otherwise.
                    if candidates {
                        (
                            Asked::Decided(arc),
                            BindingHanded {
                                candidates: true,
                                handed: Handed { list: true, ..held },
                            },
                        )
                    } else {
                        (
                            Asked::Arc(arc),
                            BindingHanded {
                                candidates,
                                handed: held,
                            },
                        )
                    }
                } else {
                    if !candidates {
                        return Err(R::AllNotAsCandidates {
                            function: named(),
                            arc: name.clone(),
                        });
                    }
                    let mut refused = decidable(transition, &function.name, arc, reach_rules);
                    if !refused.is_empty() {
                        return Err(refused.remove(0).1);
                    }
                    (
                        Asked::Decided(arc),
                        BindingHanded {
                            candidates: true,
                            handed: held,
                        },
                    )
                }
            }
        };
        if hands.candidates != handed.candidates
            || hands.handed.list != handed.handed.list
            || hands.handed.type_id != handed.handed.type_id
        {
            return Err(R::TypeMismatch {
                function: named(),
                input: name.clone(),
                hands: written(&hands),
                asked: written(handed),
            });
        }
        Ok(asked)
    };
    // What each name is, `None` for one refused, by which nothing else is judged.
    let mut inputs: Vec<Option<Asked>> = Vec::with_capacity(asks.len());
    for (at, (name, handed)) in asks.iter().zip(&function.handed).enumerate() {
        match one(name, handed) {
            Ok(asked) => inputs.push(Some(asked)),
            Err(refusal) => {
                if before(at) == 0 {
                    refused.push((arcs_of(&refusal, name), refusal));
                }
                inputs.push(None);
            }
        }
    }
    // An arc it decides is paired by no `same_key`, whose partner the
    // engine would look up before the function picks it: each pair as
    // written, its first side first.
    let mut pairs = Vec::new();
    if let Some(guard) = &transition.guard {
        guard.visit(&mut |part| {
            if let crate::guard::GuardInfo::SameKey { arcs } = part {
                pairs.push(arcs);
            }
        });
    }
    for [first, second] in pairs {
        for (side, other) in [(first, second), (second, first)] {
            let decided = inputs.iter().any(|input| {
                matches!(input, Some(Asked::Decided(arc)) if transition.input_names[*arc] == side.arc)
            });
            if decided {
                let refusal = R::PairedBySameKey {
                    function: named(),
                    arc: side.arc.clone(),
                    key: side.key.clone(),
                    other: other.arc.clone(),
                };
                refused.push((vec![side.arc.clone(), other.arc.clone()], refusal));
            }
        }
    }
    // The arcs it decides, in the order it asks for them, for a refusal's
    // words.
    let decided: Vec<String> = function
        .asks
        .iter()
        .zip(&inputs)
        .filter(|(_, input)| matches!(input, Some(Asked::Decided(_))))
        .map(|(name, _)| name.clone())
        .collect();
    let amounts = transition.amounts.as_deref();
    let amounts: Vec<String> = amounts.map_or_else(Vec::new, |amounts| {
        amounts
            .named
            .iter()
            .map(|named| named.name.clone())
            .collect()
    });
    let mut gives = Vec::with_capacity(function.gives.len());
    for (at, (name, given)) in function.gives.iter().zip(&function.given).enumerate() {
        match function.gives[..at]
            .iter()
            .filter(|given| *given == name)
            .count()
        {
            0 => {}
            1 => {
                let (function, name) = (named(), name.clone());
                refused.push((Vec::new(), R::GivesTwice { function, name }));
                continue;
            }
            _ => continue,
        }
        // An amount that arcs of the transition name, of whose type the number is
        // (`amount_arcs`).
        if let Gives::Amount(_) = given
            && let Some(amount) = amounts.iter().position(|amount| amount == name)
        {
            gives.push(GivenFor::Amount(amount));
            continue;
        }
        let asked = function
            .asks
            .iter()
            .zip(&inputs)
            .position(|(asked, input)| {
                asked == name && matches!(input, None | Some(Asked::Decided(_)))
            });
        let Some(asked) = asked else {
            let refusal = R::GivesUndecided {
                function: named(),
                name: name.clone(),
                decides: decided.clone(),
                amounts: amounts.clone(),
            };
            refused.push((vec![name.clone()], refusal));
            continue;
        };
        if inputs[asked].is_none() {
            continue;
        }
        let holds = &function.handed[asked].handed;
        let gives_as = match given {
            Gives::Tokens(tokens) if tokens.type_id == holds.type_id => None,
            Gives::Tokens(tokens) => Some(format!("Vec<&{}>", tokens.type_name)),
            Gives::Amount(kind) => Some(kind.number_type().to_owned()),
        };
        if let Some(gives) = gives_as {
            let refusal = R::GivesTypeMismatch {
                function: named(),
                arc: name.clone(),
                gives,
                holds: holds.type_name.to_owned(),
            };
            refused.push((vec![name.clone()], refusal));
            continue;
        }
        gives.push(GivenFor::Tokens(asked));
    }
    for arc in decided.iter().filter(|arc| !function.gives.contains(arc)) {
        let refusal = R::NotGiven {
            function: named(),
            arc: arc.clone(),
            decides: decided.clone(),
        };
        refused.push((vec![arc.clone()], refusal));
    }
    let inputs: Vec<Asked> = inputs.into_iter().flatten().collect();
    if !refused.is_empty() {
        return Err(refused);
    }
    let mut decides: Vec<usize> = inputs
        .iter()
        .filter_map(|input| match input {
            Asked::Decided(arc) => Some(*arc),
            _ => None,
        })
        .collect();
    decides.sort_unstable();
    Ok(Some(Box::new(Checked {
        inputs,
        decides,
        gives,
        standard: None,
    })))
}

/// The arcs `refusal`, of the name `asked` for, is of.
fn arcs_of(refusal: &BindingFunctionRefusal, asked: &str) -> Vec<String> {
    let mut arcs = vec![asked.to_owned()];
    match refusal {
        BindingFunctionRefusal::SurveyBesideTake { takes, .. } => arcs.push(takes.clone()),
        BindingFunctionRefusal::FollowedByReach { reaching, .. } => arcs.push(reaching.clone()),
        _ => {}
    }
    arcs
}

/// [`check`] for a standard binding function: the arcs it names, each
/// once, each an input arc of `transition` that takes all; the arcs it
/// decides, those named or every one of the transition's, of which it has
/// one at least; and each decidable ([`decidable`]).
fn check_standard(
    transition: &TransitionSlot,
    standard: &Standard,
    reach_rules: &[Vec<OutputRule>],
) -> Result<Checked, OfArcs<BindingFunctionRefusal>> {
    use BindingFunctionRefusal as R;
    let function = standard.kind.name();
    let named = || function.to_owned();
    // An amount that the transition's arcs name, which is its one, bounded
    // (`amount_arcs`).
    if standard.kind == StandardKind::AsMuchAsFits
        && let Some(amounts) = transition.amounts.as_deref()
        && let Some(amount) =
            (amounts.named.iter()).position(|named| named.name == standard.arcs[0])
    {
        return Ok(Checked {
            inputs: Vec::new(),
            decides: Vec::new(),
            gives: vec![GivenFor::Amount(amount)],
            standard: Some(standard.clone()),
        });
    }
    let mut refused: OfArcs<R> = Vec::new();
    let names = &standard.arcs;
    let before = |at: usize| {
        names[..at]
            .iter()
            .filter(|name| **name == names[at])
            .count()
    };
    for at in (0..names.len()).filter(|&at| before(at) == 1) {
        let (function, arc) = (named(), names[at].clone());
        refused.push((vec![arc.clone()], R::NamedTwice { function, arc }));
    }
    let first = (0..names.len()).filter(|&at| before(at) == 0);
    for name in first.map(|at| &names[at]) {
        let arc = transition.input_names.iter().position(|arc| arc == name);
        let of_an_amount = || transition.amounts.as_deref()?.kind_of(name);
        let kind = arc.map(|arc| transition.inputs[arc].1);
        let Some(kind) = kind.or_else(of_an_amount) else {
            let (function, name) = (named(), name.clone());
            refused.push((Vec::new(), R::NoSuchArc { function, name }));
            continue;
        };
        if !kind.takes_every() {
            let (function, arc) = (named(), name.clone());
            let refusal = R::NotAnArcOfAll {
                function,
                arc: arc.clone(),
                kind,
            };
            refused.push((vec![arc], refusal));
        }
    }
    let decides = decided_by_standard(transition, standard);
    if decides.is_empty() && refused.is_empty() {
        refused.push((Vec::new(), R::NoArcOfAll { function: named() }));
    }
    for &arc in &decides {
        refused.extend(decidable(transition, function, arc, reach_rules));
    }
    if !refused.is_empty() {
        return Err(refused);
    }
    Ok(Checked {
        inputs: Vec::new(),
        decides,
        gives: Vec::new(),
        standard: Some(standard.clone()),
    })
}

/// The input arcs of `transition` the standard binding function `standard`
/// decides, by index, in declaration order: those of all it names, or
/// every one of the transition's where it names none.
fn decided_by_standard(transition: &TransitionSlot, standard: &Standard) -> Vec<usize> {
    transition
        .inputs
        .iter()
        .zip(&transition.input_names)
        .enumerate()
        .filter(|(_, ((_, kind), name))| {
            kind.takes_every() && (standard.arcs.is_empty() || standard.arcs.contains(name))
        })
        .map(|(arc, _)| arc)
        .collect()
}

/// Refuses an arc of all at `arc` of `transition` that the binding function
/// `function` decides where it has a filter over all, which would choose
/// its tokens too, or where a reach entry's number follows it, which no
/// level the function is handed judges: each such reason. `reach_rules` are its
/// arcs' reach entries, as the build resolved them.
fn decidable(
    transition: &TransitionSlot,
    function: &str,
    arc: usize,
    reach_rules: &[Vec<OutputRule>],
) -> OfArcs<BindingFunctionRefusal> {
    let mut refused = Vec::new();
    let name = &transition.input_names[arc];
    if let Some(filter) = transition.filters[arc]
        .as_ref()
        .and_then(crate::filter::Filter::over_all)
    {
        let refusal = BindingFunctionRefusal::FilterOverAll {
            function: function.to_owned(),
            arc: name.clone(),
            filter: filter.name().to_owned(),
        };
        refused.push((vec![name.clone()], refusal));
    }
    for (reaching, rules) in reach_rules.iter().enumerate() {
        if let Some(entry) = rules
            .iter()
            .position(|rule| rule.at_most == Some(Amount::Took(arc)))
        {
            let reaching_arc = transition.input_names[reaching].clone();
            let refusal = BindingFunctionRefusal::FollowedByReach {
                function: function.to_owned(),
                arc: name.clone(),
                reach: transition.reaches[reaching][entry].place.clone(),
                reaching: reaching_arc.clone(),
            };
            refused.push((vec![name.clone(), reaching_arc], refusal));
        }
    }
    refused
}

/// The input arcs of `transition` that take and that its binding function
/// decides, by index, read off its declaration before the build checks it:
/// those a designer's asks for as candidates, and those of all a standard
/// one names, or every one where it names none. What the check of arcs that
/// share a place counts as decided. None without one.
pub(crate) fn decided_as_declared(transition: &TransitionSlot) -> Vec<usize> {
    let Some(function) = transition.binding_function.as_ref() else {
        return Vec::new();
    };
    if let Some(standard) = &function.standard {
        return decided_by_standard(transition, standard);
    }
    transition
        .inputs
        .iter()
        .zip(&transition.input_names)
        .enumerate()
        .filter(|(_, ((_, kind), name))| {
            kind.consumes()
                && function
                    .asks
                    .iter()
                    .zip(&function.handed)
                    .any(|(asked, handed)| asked == *name && handed.candidates)
        })
        .map(|(arc, _)| arc)
        .collect()
}

/// The refusal of a binding function on `transition` where it fires in
/// batches, as its batch is checked: each time of a batch firing takes a
/// number of tokens, and no arc of it takes all.
pub(crate) fn refused_on_batch(transition: &TransitionSlot) -> Option<BindingFunctionRefusal> {
    let function = transition.binding_function.as_ref()?;
    transition.batch.map(|_| BindingFunctionRefusal::OnBatch {
        function: function.name.clone(),
    })
}

/// The first input arc of `transition` that takes from `place` all, or
/// the tokens its binding function picks, an arc named in `decided`: what
/// a survey there reads what is left by.
fn taking_at(transition: &TransitionSlot, place: PlaceId, decided: &[&String]) -> Option<usize> {
    transition
        .inputs
        .iter()
        .zip(&transition.input_names)
        .position(|(&(at, kind), name)| {
            at == place && kind.consumes() && (kind.takes_every() || decided.contains(&name))
        })
}

/// What one value of `type_id` hands a binding function, `&T`.
fn one(type_id: TypeId, type_name: &'static str) -> BindingHanded {
    BindingHanded {
        candidates: false,
        handed: Handed {
            list: false,
            type_id,
            type_name,
        },
    }
}

/// An argument as it is written: `&T`, `&[&T]` or `Candidates<'_, T>`.
pub(crate) fn written(handed: &BindingHanded) -> String {
    let name = handed.handed.type_name;
    if handed.candidates {
        format!("Candidates<'_, {name}>")
    } else if handed.handed.list {
        format!("&[&{name}]")
    } else {
        format!("&{name}")
    }
}

/// What a binding function failed with, as it goes on through the search:
/// its panic, or the panic of an answer it should not have given, marked as
/// its own, so that the net tells it apart from a guard's and a filter's
/// failure (`TransitionStatus::binding_failed`). The net takes the mark off
/// before the panic goes on to the caller.
pub(crate) struct Failed(pub(crate) Box<dyn Any + Send>);

/// `payload` with a binding function's mark taken off, and whether it had
/// it.
pub(crate) fn unmarked(payload: Box<dyn Any + Send>) -> (Box<dyn Any + Send>, bool) {
    match payload.downcast::<Failed>() {
        Ok(failed) => (failed.0, true),
        Err(payload) => (payload, false),
    }
}

// ----- the function's type ------------------------------------------------------

/// A function that can be a designer's binding function asking for the
/// names `Names` and giving the arcs `Gives`: `Fn` of one argument per name,
/// each `&T`, `&[&T]` or `Candidates<'_, T>` (see the
/// [module](crate::binding_function)), answering `Option<Answer>`, `Answer`
/// a tuple of one `Vec<&T>` per arc it gives, each borrowing what it was
/// handed. `Args` and `Answer` are inferred and never written.
///
/// Implemented for every such `Fn` of arity 0 to 16 that is `Send + Sync +
/// 'static` and answers for every lifetime of what it is handed, with a
/// tuple of as many names, each `Into<String>`, and a tuple of names as
/// long as its answer; sealed.
#[diagnostic::on_unimplemented(
    message = "this binding function does not take one argument for each name it asks for, or \
               does not answer one `Vec<&T>` of what it was handed for each arc it gives",
    label = "a binding function of the names `{Names}`, giving `{Gives}`",
    note = "a binding function names what it asks for and takes one argument per name, in the \
            same order, and answers `Option` of a tuple with one `Vec<&T>` per arc it gives: \
            `fn heaviest_two(parcels: Candidates<'_, Parcel>) -> Option<(Vec<&Parcel>,)>`, \
            `BindingFunction::function(\"heaviest_two\", (\"parcels\",), (\"parcels\",), heaviest_two)`",
    note = "it is a function defined with `fn`, whose answer borrows what it was handed: a \
            closure cannot say so; it is `Send + Sync + 'static`"
)]
pub trait BindingFn<Names, Gives, Args, Answer>:
    BindingFnSealed<Names, Gives, Args, Answer>
{
}

impl<T: 'static> BindingArg for &T {
    type Of<'v> = &'v T;
    type Gathered<'a> = &'a T;

    fn handed() -> BindingHanded {
        BindingHanded {
            candidates: false,
            handed: Handed {
                list: false,
                type_id: TypeId::of::<T>(),
                type_name: std::any::type_name::<T>(),
            },
        }
    }

    fn gather<'a>(input: &BindingInput<'a>) -> &'a T {
        match input {
            BindingInput::One(value) => value
                .downcast_ref::<T>()
                .expect("the build checked the input's type"),
            _ => unreachable!("the build checked the input hands one value"),
        }
    }

    fn view<'v>(gathered: &'v &T) -> &'v T {
        gathered
    }
}

impl<T: 'static> BindingArg for &[&T] {
    type Of<'v> = &'v [&'v T];
    type Gathered<'a> = Vec<&'a T>;

    fn handed() -> BindingHanded {
        BindingHanded {
            candidates: false,
            handed: Handed {
                list: true,
                type_id: TypeId::of::<T>(),
                type_name: std::any::type_name::<T>(),
            },
        }
    }

    fn gather<'a>(input: &BindingInput<'a>) -> Vec<&'a T> {
        match input {
            BindingInput::Many(values) => typed(values),
            _ => unreachable!("the build checked the input hands a list"),
        }
    }

    fn view<'v>(gathered: &'v Vec<&T>) -> &'v [&'v T] {
        gathered
    }
}

impl<T: 'static> BindingArg for Candidates<'_, T> {
    type Of<'v> = Candidates<'v, T>;
    type Gathered<'a> = (Vec<&'a T>, Level<i64>, (u32, Option<u32>));

    fn handed() -> BindingHanded {
        BindingHanded {
            candidates: true,
            handed: Handed {
                list: true,
                type_id: TypeId::of::<T>(),
                type_name: std::any::type_name::<T>(),
            },
        }
    }

    fn gather<'a>(input: &BindingInput<'a>) -> Self::Gathered<'a> {
        match input {
            BindingInput::Candidates(values, level, limits) => (typed(values), *level, *limits),
            _ => unreachable!("the build checked the input hands candidates"),
        }
    }

    fn view<'v>(gathered: &'v Self::Gathered<'_>) -> Candidates<'v, T> {
        let (tokens, level, (at_least, at_most)) = gathered;
        Candidates {
            at_least: *at_least,
            at_most: *at_most,
            ..Candidates::new(tokens, level)
        }
    }
}

/// `values`, each the build checked is a `T`, as `T`s.
fn typed<'a, T: 'static>(values: &[&'a dyn Any]) -> Vec<&'a T> {
    values
        .iter()
        .map(|value| {
            value
                .downcast_ref::<T>()
                .expect("the build checked the input's type")
        })
        .collect()
}

impl<T: 'static> BindingGive for Vec<&T> {
    type Of<'v> = Vec<&'v T>;

    fn given() -> Gives {
        Gives::Tokens(Handed {
            list: true,
            type_id: TypeId::of::<T>(),
            type_name: std::any::type_name::<T>(),
        })
    }

    fn answered(of: Vec<&T>) -> Answered {
        Answered::Tokens(
            of.into_iter()
                .map(|token| std::ptr::from_ref(token).cast::<()>())
                .collect(),
        )
    }
}

macro_rules! gives_an_amount {
    ($($number:ty),*) => {$(
        impl BindingGive for $number {
            type Of<'v> = $number;

            fn given() -> Gives {
                Gives::Amount(<$number>::KIND)
            }

            fn answered(of: $number) -> Answered {
                Answered::Amount(of.any())
            }
        }
    )*};
}
gives_an_amount!(i64, f64);

// Each argument's type is read off the function twice, as a guard's is: as
// written, `Fn(A0, ..) -> Option<Answer>`, which is how it is inferred from
// the function's signature, and for every lifetime of what it is handed,
// `for<'v> BindingCall<'v, ..>`, which is how it is called, its answer
// borrowing what it was handed.
macro_rules! impl_binding_function {
    ($(($t:ident, $r:ident, $i:tt)),*) => {
        impl<$($t: BindingArg,)*> BindingArgs for ($($t,)*) {
            type Of<'v> = ($(<$t as BindingArg>::Of<'v>,)*);
            type Gathered<'a> = ($(<$t as BindingArg>::Gathered<'a>,)*);

            fn handed() -> Vec<BindingHanded> {
                vec![$(<$t as BindingArg>::handed()),*]
            }

            #[allow(unused_variables, clippy::unused_unit)]
            fn gather<'a>(inputs: &[BindingInput<'a>]) -> Self::Gathered<'a> {
                ($(<$t as BindingArg>::gather(&inputs[$i]),)*)
            }

            #[allow(unused_variables, clippy::unused_unit)]
            fn view<'v>(gathered: &'v Self::Gathered<'_>) -> Self::Of<'v> {
                ($(<$t as BindingArg>::view(&gathered.$i),)*)
            }
        }

        impl<'v, F, Answer, $($t,)*> BindingCall<'v, ($($t,)*), Answer> for F
        where
            $($t: BindingArg,)*
            Answer: BindingAnswer,
            F: Fn($(<$t as BindingArg>::Of<'v>),*) -> Option<<Answer as BindingAnswer>::Of<'v>>,
        {
            #[allow(unused_variables)]
            fn call_with(
                &self,
                args: ($(<$t as BindingArg>::Of<'v>,)*),
            ) -> Option<<Answer as BindingAnswer>::Of<'v>> {
                self($(args.$i),*)
            }
        }

        impl<F, Answer, Gives, $($t, $r,)*> BindingFnSealed<($($r,)*), Gives, ($($t,)*), Answer> for F
        where
            $($t: BindingArg, $r: Into<String>,)*
            Answer: BindingAnswer,
            Gives: GivesNames<Answer>,
            F: Fn($($t),*) -> Option<Answer>
                + for<'v> BindingCall<'v, ($($t,)*), Answer>
                + Send
                + Sync
                + 'static,
        {
            #[allow(unused_variables)]
            fn erase(self, names: ($($r,)*), gives: Gives) -> ErasedBinding {
                ErasedBinding {
                    asks: vec![$(names.$i.into()),*],
                    gives: gives.names(),
                    handed: <($($t,)*) as BindingArgs>::handed(),
                    given: <Answer as BindingAnswer>::given(),
                    call: Arc::new(move |inputs: &[BindingInput<'_>]| {
                        let gathered = <($($t,)*) as BindingArgs>::gather(inputs);
                        let answer = <F as BindingCall<'_, ($($t,)*), Answer>>::call_with(
                            &self,
                            <($($t,)*) as BindingArgs>::view(&gathered),
                        );
                        answer.map(<Answer as BindingAnswer>::answered)
                    }),
                }
            }
        }

        impl<F, Answer, Gives, $($t, $r,)*> BindingFn<($($r,)*), Gives, ($($t,)*), Answer> for F
        where
            $($t: BindingArg, $r: Into<String>,)*
            Answer: BindingAnswer,
            Gives: GivesNames<Answer>,
            F: Fn($($t),*) -> Option<Answer>
                + for<'v> BindingCall<'v, ($($t,)*), Answer>
                + Send
                + Sync
                + 'static,
        {
        }

        impl<$($t: BindingGive,)*> BindingAnswer for ($($t,)*) {
            type Of<'v> = ($(<$t as BindingGive>::Of<'v>,)*);

            fn given() -> Vec<Gives> {
                vec![$(<$t as BindingGive>::given()),*]
            }

            #[allow(unused_variables)]
            fn answered(of: Self::Of<'_>) -> Vec<Answered> {
                vec![$(<$t as BindingGive>::answered(of.$i)),*]
            }
        }

        impl<$($t, $r: Into<String>,)*> GivesNames<($($t,)*)> for ($($r,)*) {
            fn names(self) -> Vec<String> {
                vec![$(self.$i.into()),*]
            }
        }
    };
}

for_each_arity!(impl_binding_function);

#[cfg(test)]
mod tests {
    use super::*;

    const LEVEL: Level<i64> = Level {
        amount: 3,
        out: 0,
        coming: 1,
        minimum: 0,
        capacity: Some(5),
        available: 3,
        room: Some(1),
        reading: None,
        absolute_tolerance: None,
        relative_tolerance: None,
    };

    #[test]
    fn candidates_are_the_tokens_oldest_first_with_their_place_s_level() {
        let tokens = [3_u32, 1, 2];
        let handed: Vec<&u32> = tokens.iter().collect();
        let candidates = Candidates {
            at_least: 0,
            at_most: None,
            tokens: &handed,
            level: &LEVEL,
        };
        assert_eq!(candidates.len(), 3);
        assert_eq!((*candidates[0], *candidates[2]), (3, 2));
        assert_eq!(candidates.to_vec(), [&3, &1, &2]);
        assert_eq!(
            candidates.into_iter().copied().collect::<Vec<u32>>(),
            [3, 1, 2]
        );
        assert_eq!(*candidates.level(), LEVEL);
        assert!(
            std::ptr::eq(candidates[1], &tokens[1]),
            "the tokens themselves"
        );
    }

    fn heaviest_two(parcels: Candidates<'_, u32>) -> Option<(Vec<&u32>,)> {
        let mut heaviest = parcels.to_vec();
        heaviest.sort_by(|a, b| b.cmp(a));
        heaviest.truncate(2);
        Some((heaviest,))
    }

    fn fits<'a>(
        limit: &u32,
        parcels: Candidates<'a, u32>,
        van: &Level<i64>,
    ) -> Option<(Vec<&'a u32>,)> {
        let room = usize::try_from(van.room.unwrap_or(0)).unwrap_or(0);
        let fitting: Vec<&u32> = parcels.iter().copied().filter(|p| **p <= *limit).collect();
        (!fitting.is_empty()).then(|| (fitting.into_iter().take(room).collect(),))
    }

    #[test]
    fn a_binding_function_keeps_its_names_and_what_each_argument_is() {
        let made =
            BindingFunction::function("fits", ("most", "parcels", "van"), ("parcels",), fits);
        assert_eq!(made.name(), "fits");
        assert_eq!(made.asks(), ["most", "parcels", "van"]);
        assert_eq!(made.gives(), ["parcels"]);
        let kinds: Vec<(bool, bool, TypeId)> = made
            .handed
            .iter()
            .map(|handed| (handed.candidates, handed.handed.list, handed.handed.type_id))
            .collect();
        assert_eq!(
            kinds,
            [
                (false, false, TypeId::of::<u32>()),
                (true, true, TypeId::of::<u32>()),
                (false, false, TypeId::of::<Level<i64>>()),
            ]
        );
        assert_eq!(made.given.len(), 1);
        let Gives::Tokens(given) = made.given[0] else {
            panic!("it gives tokens")
        };
        assert_eq!(given.type_id, TypeId::of::<u32>());
    }

    #[test]
    fn its_answer_is_read_as_where_each_token_it_answered_stands() {
        let tokens = [3_u32, 9, 4, 9, 1];
        let made =
            BindingFunction::function("heaviest_two", ("parcels",), ("parcels",), heaviest_two);
        let inputs = [BindingInput::Candidates(
            tokens.iter().map(|token| token as &dyn Any).collect(),
            LEVEL,
            (0, None),
        )];
        let answered = made.ask(&inputs).expect("something can move");
        let at = |i: usize| std::ptr::from_ref(&tokens[i]).cast::<()>();
        assert_eq!(
            answered,
            [Answered::Tokens(vec![at(1), at(3)])],
            "the two nines, the older first"
        );
    }

    fn packed<'a>(
        order: &u32,
        items: Candidates<'a, u32>,
        packed: &Level<i64>,
        most: &u32,
    ) -> Option<(Vec<&'a u32>,)> {
        let _ = (order, packed, most);
        Some((items.to_vec(),))
    }

    /// `Pack` takes an order, which the engine picks, and every item, which
    /// its binding function decides, and puts what it packs into `Packed`.
    fn pack(asks: (&'static str, &'static str, &'static str, &'static str)) -> crate::Net {
        let mut b = crate::NetBuilder::new();
        let orders = b.place::<u32>("Orders");
        let items = b.place::<u32>("Items");
        let packed_place = b.place::<u32>("Packed");
        b.param("most", 3_u32);
        b.transition(
            "Pack",
            (
                crate::TakeArc::new(orders).named("order"),
                crate::ResetArc::new(items).named("items"),
            ),
            (packed_place.named("packed"),),
            |order: crate::Lent<u32>, _: Vec<crate::Lent<u32>>| (*order,),
        )
        .binding_function(BindingFunction::function(
            "packing",
            asks,
            ("items",),
            packed,
        ));
        b.build().expect("the net builds")
    }

    #[test]
    fn the_build_reads_what_each_name_is_and_the_arcs_it_decides_by_their_types() {
        let net = pack(("order", "items", "packed", "most"));
        let checked = net.transitions[0]
            .binding
            .as_ref()
            .expect("read when built");
        assert_eq!(
            checked.inputs,
            [
                Asked::Arc(0),
                Asked::Decided(1),
                Asked::Level(0),
                Asked::Param("most".to_owned()),
            ]
        );
        assert_eq!(checked.decides, [1], "the arc it takes as candidates");
        let gives = [GivenFor::Tokens(1)];
        assert_eq!(checked.gives, gives, "its gives found among its names");
    }

    /// Which arcs it picks is recorded with its transition, and the place of
    /// each is a level it reads.
    #[test]
    fn an_arc_of_a_number_it_takes_as_candidates_is_one_it_decides_and_its_place_a_level_it_reads()
    {
        fn first(parcels: Candidates<'_, u32>) -> Option<(Vec<&u32>,)> {
            Some((parcels.iter().copied().take(2).collect(),))
        }
        let mut b = crate::NetBuilder::new();
        let shelf = b.place::<u32>("Shelf");
        let pallets = b.place::<u32>("Pallets");
        let vans = b.place::<u32>("Vans");
        b.transition(
            "Load",
            (
                crate::TakeArc::new(shelf).list_of(2).named("parcels"),
                crate::TakeArc::new(pallets).named("pallet"),
            ),
            (vans.named("van"),),
            |_: Vec<crate::Lent<u32>>, pallet: crate::Lent<u32>| (*pallet,),
        )
        .binding_function(BindingFunction::function(
            "first",
            ("parcels",),
            ("parcels",),
            first,
        ));
        b.transition(
            "Other",
            (crate::TakeArc::new(pallets).named("pallet"),),
            (vans.named("van"),),
            |pallet: crate::Lent<u32>| (*pallet,),
        );
        let net = b.build().expect("the net builds");
        let checked = net.transitions[0]
            .binding
            .as_ref()
            .expect("read when built");
        assert_eq!(checked.inputs, [Asked::Decided(0)]);
        assert_eq!(checked.decides, [0]);
        assert!(net.transitions[1].binding.is_none());
        assert_eq!(
            crate::kept::levels_read(&net.transitions[0]).collect::<Vec<_>>(),
            [shelf.id()]
        );
    }

    #[test]
    fn a_standard_one_keeps_its_arcs_as_named_and_asks_for_nothing() {
        let made = BindingFunction::as_much_as_fits("a");
        assert_eq!(made.name(), "as_much_as_fits");
        assert!(made.is_standard() && made.asks().is_empty() && made.gives().is_empty());
        assert_eq!(
            made.standard,
            Some(Standard {
                kind: StandardKind::AsMuchAsFits,
                arcs: vec!["a".to_owned()],
            })
        );
        let order = BindingFunction::declaration_order(&["b", "a"]);
        assert_eq!(
            order.standard.as_ref().map(|standard| &standard.arcs[..]),
            Some(&["b".to_owned(), "a".to_owned()][..]),
            "as named"
        );
    }

    /// The steps leave out a room rather than state that there is none, so
    /// this contradiction is made of a level's figures here.
    #[test]
    fn a_level_with_a_capacity_and_no_room_contradicts_itself() {
        let shelf = Level::of(3).capacity(5).build().expect("a shelf");
        let refusal = Level {
            room: None,
            ..shelf
        }
        .contradictions();
        assert_eq!(
            refusal,
            [LevelRefusal::RoomDiffers {
                room: None,
                expected: Some(2),
            }]
        );
        assert_eq!(
            LevelRefused { reasons: refusal }.to_string(),
            "a level has a room of 2, its capacity less what is present, out and coming, not none"
        );
        let keg = Level::of(1.5).out(0.5).coming(0.25).minimum(0.5);
        let keg = keg.capacity(4.0).build().expect("a keg");
        let refusal = Level { room: None, ..keg }.contradictions();
        assert_eq!(
            LevelRefused { reasons: refusal }.to_string(),
            "a level has a room of 1.75, its capacity less what is present, out and coming, not \
             none"
        );
    }

    #[test]
    fn none_says_nothing_can_move_and_a_function_may_give_no_arc() {
        fn closed(open: &bool) -> Option<()> {
            open.then_some(())
        }
        let made = BindingFunction::function("closed", ("open",), (), closed);
        assert_eq!(made.ask(&[BindingInput::One(&false)]), None);
        assert_eq!(made.ask(&[BindingInput::One(&true)]), Some(Vec::new()));
    }
}
