//! The binding function: a designer's function on a transition that says
//! what a firing takes, before it starts.
//!
//! A transition's arcs declare the limits, and its binding function chooses
//! within them. It decides each input arc that takes all it asks for as
//! [`Candidates`]: it is handed every free token the arc's filter accepts
//! that no arc the engine picks chose, oldest first, with the [`Level`] of
//! the arc's place, and answers the tokens the arc takes. The engine still
//! picks the tokens of every other arc by its search, and hands the
//! function those it names as it hands a guard; an output arc it names
//! hands the level of its place, and a parameter its value.
//!
//! What it is handed for each name it asks for is fixed by what the name is,
//! and read when the net is built:
//!
//! | the name is | the binding function is handed |
//! |---|---|
//! | an input arc that takes all, which it decides | `Candidates<'_, T>`, oldest first, with `.level()` |
//! | an input arc the engine picks, a take or a read | `&T`, or `&[&T]` for a list, as a guard is |
//! | a survey arc | `&[&T]`, what the engine's picks leave |
//! | an output arc | `&Level<i64>`, the level of its place |
//! | a parameter of the net | `&T` |
//!
//! It answers an `Option` of a tuple, one element for each arc it gives, in
//! the order of its gives: the tokens that arc takes, a `Vec<&T>` of those
//! it was handed for it. `None` says that nothing can move. The engine
//! judges the answer against every limit and never cuts it.
//!
//! Its answer borrows what it was handed, so it is a function defined with
//! `fn`, whose signature ties the two together: a closure cannot say that
//! what it returns borrows its arguments.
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
//! .binding_function(BindingFunction::function(
//!     "heaviest_two",
//!     ("parcels",),
//!     ("parcels",),
//!     heaviest_two,
//! ));
//! let net = b.build()?;
//! # let _ = net;
//! # Ok::<(), petritype::BuildError>(())
//! ```

use std::any::{Any, TypeId};
use std::fmt;
use std::ops::Deref;
use std::sync::Arc;

use crate::arity::for_each_arity;
use crate::sealed::{
    BindingAnswer, BindingArg, BindingArgs, BindingCall, BindingFnSealed, BindingGive,
    BindingHanded, BindingInput, ErasedBinding, ErasedBindingFn, GivesNames, Handed,
};

// ----- what it is handed --------------------------------------------------------

/// The level of a place, as a binding function is handed it: `amount`, the
/// tokens present; `out`, those firings reserved, in flight or between
/// tries took from it; `coming`, the room firings reserved there beyond
/// their own tokens out of it; its `minimum` and its `capacity`, `None` for
/// none; `available`, what is present above the minimum; and `room`, the
/// capacity less what is present, out and coming, `None` without a
/// capacity. At a place of tokens each is a whole number of tokens,
/// `Level<i64>`, and none is below 0.
///
/// It is handed as the arcs the engine picks leave the place: what they
/// take there is gone from `amount`, and at a place with a capacity the
/// room the transition's output arcs of a fixed number reserve there, a
/// number or as many as an arc of a number takes, is counted as `coming`.
/// So `available` is the most the function may take there and `room` the
/// most it may send there, as far as the engine's own picks go. At a place
/// without a capacity nothing is coming. Within the enabling degree, an
/// earlier firing's tokens are out and its room is coming.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Level<Q> {
    /// What is present.
    pub amount: Q,
    /// What firings reserved, in flight or between tries took from it.
    pub out: Q,
    /// The room firings reserved there beyond their own tokens out of it.
    pub coming: Q,
    /// Its minimum, 0 where none is declared.
    pub minimum: Q,
    /// Its capacity, `None` where none is declared.
    pub capacity: Option<Q>,
    /// What is present above its minimum.
    pub available: Q,
    /// Its capacity less what is present, out and coming; `None` without
    /// a capacity.
    pub room: Option<Q>,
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
}

impl<'a, T> Candidates<'a, T> {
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
            .finish()
    }
}

// ----- the function -------------------------------------------------------------

/// A transition's binding function, given with
/// [`TransitionBuilder::binding_function`](crate::TransitionBuilder::binding_function).
/// See the [module](crate::binding_function) for what it is handed and
/// answers.
#[derive(Clone)]
#[expect(
    dead_code,
    reason = "the build and the search read it, as later commits build"
)]
pub struct BindingFunction {
    name: String,
    /// The names it asks for, in the order of the function's arguments.
    asks: Vec<String>,
    /// The arcs it gives, in the order of its answer's elements.
    gives: Vec<String>,
    /// What each argument of the function is, beside
    /// [`asks`](BindingFunction::asks).
    handed: Vec<BindingHanded>,
    /// What each element of its answer holds, beside
    /// [`gives`](BindingFunction::gives).
    given: Vec<Handed>,
    /// The type of the function itself: what tells two functions under one
    /// name apart, which a build refuses.
    function: TypeId,
    call: Arc<ErasedBindingFn>,
}

impl BindingFunction {
    /// A designer's binding function: `f`, named `name`, handed what `asks`
    /// names, in that order, and answering the tokens of each arc `gives`
    /// names, in that order, or `None` where nothing can move.
    ///
    /// `asks` is a tuple of names, each an input arc of the transition it
    /// is given to, an output arc of it, or a parameter of the net,
    /// `("parcels", "van", "most")`, and `("parcels",)` for one; `f` takes
    /// one argument per name, in the same order, and each argument's type
    /// says what it is ([module](crate::binding_function)): an input arc it
    /// takes as `Candidates<'_, T>` is one it decides. `gives` names the
    /// arcs it decides, and `f` answers `Option` of a tuple of one
    /// `Vec<&T>` per name, `()` where it gives none.
    ///
    /// The name is what the wire and a drawing show of it, and one name
    /// stands for one function in a net, among its filters, guards,
    /// priorities, selector, timings, placement functions and binding
    /// functions ([`BuildError::DuplicateFunctionName`](crate::BuildError::DuplicateFunctionName)).
    /// It is asked as a question, which changes no net and gives the same
    /// answer for the same inputs. A panic in it, or an answer of a token
    /// it was not handed or of one token twice, goes on to the caller of
    /// whatever asked it, as a guard's panic does.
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
            call,
        }
    }

    /// Its name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The input arcs, output arcs and parameters it asks for, by name, in
    /// the order of the function's arguments.
    pub fn asks(&self) -> &[String] {
        &self.asks
    }

    /// The arcs it gives the tokens of, by name, in the order of its
    /// answer's elements.
    pub fn gives(&self) -> &[String] {
        &self.gives
    }

    /// The type of the function itself, which tells two functions under
    /// one name apart.
    #[expect(
        dead_code,
        reason = "the one-name rule reads it, as the next commit builds"
    )]
    pub(crate) fn type_id(&self) -> TypeId {
        self.function
    }

    /// What each argument of the function is, in the order of its names.
    #[cfg_attr(not(test), expect(dead_code, reason = "read as later commits build"))]
    pub(crate) fn handed(&self) -> &[BindingHanded] {
        &self.handed
    }

    /// What each element of its answer holds, in the order of its gives.
    #[cfg_attr(not(test), expect(dead_code, reason = "read as later commits build"))]
    pub(crate) fn given(&self) -> &[Handed] {
        &self.given
    }

    /// Asks it of these inputs, one per name it asks for, in that order:
    /// `None` where it says nothing can move, else where each token it
    /// answered stands, arc by arc in the order of its gives.
    #[cfg_attr(not(test), expect(dead_code, reason = "read as later commits build"))]
    pub(crate) fn ask(&self, inputs: &[BindingInput<'_>]) -> Option<Vec<Vec<*const ()>>> {
        (self.call)(inputs)
    }
}

impl fmt::Debug for BindingFunction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BindingFunction")
            .field("name", &self.name)
            .field("asks", &self.asks)
            .field("gives", &self.gives)
            .finish_non_exhaustive()
    }
}

/// Two are equal when they have the same name: the name is what the wire
/// carries, and a net holds one function under a name.
impl PartialEq for BindingFunction {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
    }
}

impl Eq for BindingFunction {}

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
    /// A parameter of the net, by its name.
    Param(String),
}

/// The binding function of a transition with each name it asks for found
/// when the net was built: what the search asks.
#[derive(Clone, Debug)]
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "the search asks it, as a later commit builds")
)]
pub(crate) struct Checked {
    /// What each name it asks for is, in the order of its names.
    pub(crate) inputs: Vec<Asked>,
    /// The input arcs it decides, by index, in declaration order.
    pub(crate) decides: Vec<usize>,
    /// For each arc it gives, in the order of its gives, the position among
    /// its names of the arc's candidates.
    pub(crate) gives: Vec<usize>,
}

/// The binding function of `transition`, each name it asks for found among
/// its arcs and the net's parameters: an input arc it takes as candidates
/// is one it decides.
pub(crate) fn check(
    transition: &crate::transition::TransitionSlot,
    params: &[crate::param::ParamSlot],
) -> Option<Checked> {
    let function = transition.binding_function.as_ref()?;
    let mut inputs = Vec::with_capacity(function.asks.len());
    for (name, handed) in function.asks.iter().zip(&function.handed) {
        let input = transition.input_names.iter().position(|arc| arc == name);
        let output = transition.output_names.iter().position(|arc| arc == name);
        inputs.push(match (input, output) {
            (Some(arc), _) if handed.candidates => Asked::Decided(arc),
            (Some(arc), _) => Asked::Arc(arc),
            (None, Some(arc)) => Asked::Level(arc),
            (None, None) if crate::param::param_slot(params, name).is_some() => {
                Asked::Param(name.clone())
            }
            (None, None) => continue,
        });
    }
    let mut decides: Vec<usize> = inputs
        .iter()
        .filter_map(|input| match input {
            Asked::Decided(arc) => Some(*arc),
            _ => None,
        })
        .collect();
    decides.sort_unstable();
    let gives = function
        .gives
        .iter()
        .filter_map(|name| {
            function
                .asks
                .iter()
                .zip(&inputs)
                .position(|(asked, input)| asked == name && matches!(input, Asked::Decided(_)))
        })
        .collect();
    Some(Checked {
        inputs,
        decides,
        gives,
    })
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
    type Gathered<'a> = (Vec<&'a T>, Level<i64>);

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

    fn gather<'a>(input: &BindingInput<'a>) -> (Vec<&'a T>, Level<i64>) {
        match input {
            BindingInput::Candidates(values, level) => (typed(values), *level),
            _ => unreachable!("the build checked the input hands candidates"),
        }
    }

    fn view<'v>(gathered: &'v (Vec<&T>, Level<i64>)) -> Candidates<'v, T> {
        Candidates {
            tokens: &gathered.0,
            level: &gathered.1,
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

    fn given() -> Handed {
        Handed {
            list: true,
            type_id: TypeId::of::<T>(),
            type_name: std::any::type_name::<T>(),
        }
    }

    fn addresses(of: Vec<&T>) -> Vec<*const ()> {
        of.into_iter()
            .map(|token| std::ptr::from_ref(token).cast::<()>())
            .collect()
    }
}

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
                        answer.map(<Answer as BindingAnswer>::addresses)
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

            fn given() -> Vec<Handed> {
                vec![$(<$t as BindingGive>::given()),*]
            }

            #[allow(unused_variables)]
            fn addresses(of: Self::Of<'_>) -> Vec<Vec<*const ()>> {
                vec![$(<$t as BindingGive>::addresses(of.$i)),*]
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
    };

    #[test]
    fn candidates_are_the_tokens_oldest_first_with_their_place_s_level() {
        let tokens = [3_u32, 1, 2];
        let handed: Vec<&u32> = tokens.iter().collect();
        let candidates = Candidates {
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
            .handed()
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
        assert_eq!(made.given().len(), 1);
        assert_eq!(made.given()[0].type_id, TypeId::of::<u32>());
    }

    #[test]
    fn its_answer_is_read_as_where_each_token_it_answered_stands() {
        let tokens = [3_u32, 9, 4, 9, 1];
        let made =
            BindingFunction::function("heaviest_two", ("parcels",), ("parcels",), heaviest_two);
        let inputs = [BindingInput::Candidates(
            tokens.iter().map(|token| token as &dyn Any).collect(),
            LEVEL,
        )];
        let answered = made.ask(&inputs).expect("something can move");
        let at = |i: usize| std::ptr::from_ref(&tokens[i]).cast::<()>();
        assert_eq!(
            answered,
            [vec![at(1), at(3)]],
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
        assert_eq!(checked.gives, [1], "its gives found among its names");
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
