//! What an async function is handed for a token: an owned loan, [`Loan`]
//! for a token it takes and [`ReadLoan`] for one it reads, which its
//! future may hold across its waits, as a [`Lent`](crate::Lent) cannot,
//! since a borrow lasts one call and a future outlives the call that made
//! it ([`NetBuilder::transition_async`](crate::NetBuilder::transition_async)).
//!
//! A loan is a share of a token the engine keeps. While any share of a
//! token lives beside its place's own, the token is in use: an arc that
//! takes passes over it. So a loan moved out of the future, sent on a
//! channel say, keeps its token in use until it is dropped.

use std::fmt;
use std::marker::PhantomData;
use std::ops::Deref;
use std::sync::Arc;

use crate::lent::{PassOn, PassOnAll, Ticket};
use crate::place::ErasedToken;

/// Why a loan's share is of its type: the arc it came by holds a
/// `PlaceRef<T>`, and a place holds tokens of its type alone.
const TYPED: &str = "a loan's token has the type of its place";

/// A token a [`TakeArc`](crate::TakeArc) or a
/// [`ResetArc`](crate::ResetArc) took, lent to an async function to own:
/// what such an arc hands it, one for a take arc and a list for one that
/// declares a [list](crate::TakeArc::list_of), or for all.
///
/// As with a [`Lent`](crate::Lent), the engine keeps the token while the
/// function runs, so a firing that fails leaves it where it was, with its
/// id. The function reads it through `Deref`, compares it as its token
/// (`colour == "red"`, `count > 3`), and sends it on as it is with
/// [`pass_on`](Loan::pass_on). A loan neither passed on nor in a failed
/// firing is used up when the firing lands.
///
/// A loan is owned, so the future may keep it across its waits. A loan
/// moved out of the future keeps its token in use until it is dropped. The
/// net whose function was handed it finds that at the next call that lands,
/// of that net or one around it, or as that net lends one inside it to a
/// scope ([`subnet_scope`](crate::Net::subnet_scope),
/// [`nested_scope`](crate::Net::nested_scope)).
///
/// ```
/// use petritype::{Loan, NetBuilder, TakeArc};
///
/// let mut b = NetBuilder::new();
/// let urls = b.place::<String>("Urls");
/// let pages = b.place::<String>("Pages");
/// b.transition_async(
///     "Fetch",
///     (TakeArc::new(urls).named("url"),),
///     (pages.named("page"),),
///     |url: Loan<String>| async move {
///         let length = url.len(); // held across any `.await` here
///         (format!("{} bytes from {}", length, *url),)
///     },
/// );
/// b.build()?;
/// # Ok::<(), petritype::BuildError>(())
/// ```
pub struct Loan<T> {
    /// A share of the token its place keeps.
    share: ErasedToken,
    /// Which token of which firing it is.
    ticket: Ticket,
    /// A share of what tells the net when the loans of the firing are all
    /// dropped, and their tokens free.
    _loaned: Arc<()>,
    token: PhantomData<fn() -> T>,
}

impl<T> Loan<T> {
    /// A share of a token a firing took, named by `ticket`, holding
    /// `loaned`.
    pub(crate) fn new(share: ErasedToken, ticket: Ticket, loaned: Arc<()>) -> Self {
        Loan {
            share,
            ticket,
            _loaned: loaned,
            token: PhantomData,
        }
    }

    /// Passes the token on, as it is, to the output arc whose result this
    /// goes in, which declares [`passing_on`](crate::OutputArc::passing_on)
    /// with the name of the arc that took it, as
    /// [`Lent::pass_on`](crate::Lent::pass_on) does. Once: it takes the
    /// loan by value.
    pub fn pass_on(self) -> PassOn<T> {
        PassOn::of(self.ticket)
    }
}

impl<T: 'static> Deref for Loan<T> {
    type Target = T;

    fn deref(&self) -> &T {
        (*self.share).downcast_ref::<T>().expect(TYPED)
    }
}

/// Passes on every loan of a list at once: `urls.pass_on()`.
impl<T> PassOnAll<T> for Vec<Loan<T>> {
    fn pass_on(self) -> Vec<PassOn<T>> {
        self.into_iter().map(Loan::pass_on).collect()
    }
}

/// A token a [`ReadArc`](crate::ReadArc) or a
/// [`SurveyArc`](crate::SurveyArc) reads, lent to an async function to
/// own: what such an arc hands it, one for a read arc and a list for one
/// that declares a [list](crate::ReadArc::list_of), or for all.
///
/// The token stays in its place, being read, while the firing is in
/// flight. The function reads it through `Deref` and compares it as its
/// token. A loan moved out of the future keeps its token in use until it
/// is dropped.
pub struct ReadLoan<T> {
    /// A share of the token its place keeps.
    share: ErasedToken,
    /// As a [`Loan`]'s.
    _loaned: Arc<()>,
    token: PhantomData<fn() -> T>,
}

impl<T> ReadLoan<T> {
    /// A share of a token a firing reads, holding `loaned`.
    pub(crate) fn new(share: ErasedToken, loaned: Arc<()>) -> Self {
        ReadLoan {
            share,
            _loaned: loaned,
            token: PhantomData,
        }
    }
}

impl<T: 'static> Deref for ReadLoan<T> {
    type Target = T;

    fn deref(&self) -> &T {
        (*self.share).downcast_ref::<T>().expect(TYPED)
    }
}

/// The comparisons and formatting a loan has, as a [`Lent`](crate::Lent)
/// has them: with another loan of its type, with a token of its type, and
/// a loan of a `String` with a `str`; a token of a standard type on the
/// left too. No `Ord`, whose `max` would hide the token's own.
macro_rules! loan_reads_as_its_token {
    ($loan:ident) => {
        impl<T: fmt::Debug + 'static> fmt::Debug for $loan<T> {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                fmt::Debug::fmt(&**self, f)
            }
        }

        impl<T: fmt::Display + 'static> fmt::Display for $loan<T> {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                fmt::Display::fmt(&**self, f)
            }
        }

        impl<T: PartialEq + 'static> PartialEq for $loan<T> {
            fn eq(&self, other: &$loan<T>) -> bool {
                **self == **other
            }
        }

        impl<T: Eq + 'static> Eq for $loan<T> {}

        impl<T: PartialEq + 'static> PartialEq<T> for $loan<T> {
            fn eq(&self, other: &T) -> bool {
                **self == *other
            }
        }

        impl<T: PartialOrd + 'static> PartialOrd for $loan<T> {
            fn partial_cmp(&self, other: &$loan<T>) -> Option<std::cmp::Ordering> {
                (**self).partial_cmp(&**other)
            }
        }

        impl<T: PartialOrd + 'static> PartialOrd<T> for $loan<T> {
            fn partial_cmp(&self, other: &T) -> Option<std::cmp::Ordering> {
                (**self).partial_cmp(other)
            }
        }

        impl PartialEq<str> for $loan<String> {
            fn eq(&self, other: &str) -> bool {
                self.as_str() == other
            }
        }

        impl<'b> PartialEq<&'b str> for $loan<String> {
            fn eq(&self, other: &&'b str) -> bool {
                self.as_str() == *other
            }
        }

        impl PartialOrd<str> for $loan<String> {
            fn partial_cmp(&self, other: &str) -> Option<std::cmp::Ordering> {
                self.as_str().partial_cmp(other)
            }
        }

        impl<'b> PartialOrd<&'b str> for $loan<String> {
            fn partial_cmp(&self, other: &&'b str) -> Option<std::cmp::Ordering> {
                self.as_str().partial_cmp(*other)
            }
        }

        impl PartialEq<$loan<String>> for str {
            fn eq(&self, other: &$loan<String>) -> bool {
                self == other.as_str()
            }
        }

        impl PartialEq<$loan<String>> for &str {
            fn eq(&self, other: &$loan<String>) -> bool {
                *self == other.as_str()
            }
        }
    };
}

loan_reads_as_its_token!(Loan);
loan_reads_as_its_token!(ReadLoan);

/// A token on the left of a comparison with a loan of its type: for the
/// types named.
macro_rules! token_compares_with_loans {
    ($($token:ty),* $(,)?) => {$(
        impl PartialEq<Loan<$token>> for $token {
            fn eq(&self, other: &Loan<$token>) -> bool {
                *self == **other
            }
        }

        impl PartialOrd<Loan<$token>> for $token {
            fn partial_cmp(&self, other: &Loan<$token>) -> Option<std::cmp::Ordering> {
                self.partial_cmp(&**other)
            }
        }

        impl PartialEq<ReadLoan<$token>> for $token {
            fn eq(&self, other: &ReadLoan<$token>) -> bool {
                *self == **other
            }
        }

        impl PartialOrd<ReadLoan<$token>> for $token {
            fn partial_cmp(&self, other: &ReadLoan<$token>) -> Option<std::cmp::Ordering> {
                self.partial_cmp(&**other)
            }
        }
    )*};
}

token_compares_with_loans!(
    u8, u16, u32, u64, u128, usize, i8, i16, i32, i64, i128, isize, f32, f64, bool, char, String,
);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::{FiringId, NetId};

    fn loan<T: Send + Sync + 'static>(token: T) -> Loan<T> {
        let ticket = Ticket {
            net: NetId(1),
            firing: FiringId::FIRST,
            token: 0,
        };
        Loan::new(Arc::new(token), ticket, Arc::new(()))
    }

    #[test]
    fn a_loan_reads_and_compares_as_its_token() {
        let colour = loan(String::from("red"));
        assert_eq!(colour.len(), 3);
        assert!(colour == "red" && "red" == colour);
        assert_eq!(format!("{colour} {colour:?}"), "red \"red\"");
        let (three, four) = (loan(3_u32), loan(4_u32));
        assert!(three < four && three == 3 && 4 == four && three > 2);
        let read = ReadLoan::<u32>::new(Arc::new(9_u32), Arc::new(()));
        assert!(read == 9 && 9 == read && read > 8);
    }

    #[test]
    fn a_loan_is_send_and_passed_on_once_by_its_ticket() {
        const fn assert_send<T: Send + Sync + 'static>() {}
        assert_send::<Loan<String>>();
        assert_send::<ReadLoan<String>>();
        let passed = loan(5_u32).pass_on();
        assert_eq!(passed.ticket().token, 0);
        assert_eq!(vec![loan(1_u32), loan(2_u32)].pass_on().len(), 2);
    }
}
