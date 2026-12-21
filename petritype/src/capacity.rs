//! The thread limit, and the calls on threads counted against it.
//!
//! A tree of nets, the outermost net and every net inside it at any depth,
//! has one thread limit and one count. A launching call, a `fire`, a
//! `step`, a press or a run, on any net of the tree, may state the limit,
//! a whole number of threads, which is then in force in the whole tree
//! until another call states one; a call that states none is judged by the
//! one in force, 16 where none was ever stated. Each call of a transition function on a thread
//! anywhere in the tree uses `1 / per_thread` of it, `per_thread` being its
//! transition's
//! ([`TransitionBuilder::per_thread`](crate::TransitionBuilder::per_thread)),
//! from the launch of its try until the net records how the try ended, and
//! for a function the engine abandoned until the net tells its return; an
//! inline or async function uses none. What is in use is a fact about the
//! tree, whoever launched the functions, and changes only at a call on a
//! net, never as a function returns. A firing whose function needs a thread
//! launches only when its share, added to what is in use, is no more than
//! the limit. The sum is a sum of fractions, compared exactly in whole
//! numbers, never in floating point. A net a scope lends counts the calls in
//! the nets around it, which the scope lends it. Where the system refuses a
//! thread to a launch anywhere in the tree while a call counts, the limit is
//! reached for the whole tree until a call's share is given back anywhere
//! in it ([`Net::thread_refused`](crate::Net::thread_refused)).

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::num::{NonZeroU32, NonZeroUsize};

/// How many calls of transition functions are on threads at each
/// `per_thread`, none at 0.
pub(crate) type InUse = BTreeMap<NonZeroU32, u64>;

/// What a scope lends a net of the calls on threads in the nets around
/// it, by their `per_thread`, which its own count leaves out, as they were
/// when the scope began. The nets around cannot change while it is lent: a
/// call on it changes only it and the nets inside it. The other nets of a
/// token lent beside it can, and their later calls are not counted here.
#[derive(Debug)]
pub(crate) struct ThreadsLent {
    pub(crate) around: InUse,
}

/// `counts` with `more` added, at each `per_thread`.
pub(crate) fn added(mut counts: InUse, more: &InUse) -> InUse {
    for (&per_thread, &count) in more {
        *counts.entry(per_thread).or_default() += count;
    }
    counts
}

/// `counts` less `fewer`, at each `per_thread`, none below 0 and no entry
/// at 0.
pub(crate) fn less(mut counts: InUse, fewer: &InUse) -> InUse {
    for (per_thread, &count) in fewer {
        if let Some(left) = counts.get_mut(per_thread) {
            *left = left.saturating_sub(count);
        }
    }
    counts.retain(|_, count| *count > 0);
    counts
}

/// What a launching call has of its threads: the cap, and the functions
/// in flight on a thread by their `per_thread`.
///
/// It is the call's own account, begun from what the net has in use.
/// [`fits`](Capacity::fits) answers whether one more transition function
/// can start, [`take`](Capacity::take) counts one in as it launches and
/// [`release`](Capacity::release) counts it out as its firing is taken
/// back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Capacity {
    /// The capacity in threads.
    cap: NonZeroUsize,
    /// How many functions are in flight on a thread at each `per_thread`;
    /// no entry is 0.
    in_flight: BTreeMap<NonZeroU32, u64>,
    /// Whether the system has refused a thread below the cap while a
    /// transition function was in flight, in this call or before it in the
    /// tree: until one is counted out, no function that needs a thread
    /// starts, as if the cap were reached.
    refused: bool,
}

impl Capacity {
    /// An account with nothing in flight.
    pub(crate) fn new(cap: NonZeroUsize) -> Capacity {
        Capacity::with(cap, BTreeMap::new())
    }

    /// An account of `cap` with `in_flight` in use, how many functions at
    /// each `per_thread`.
    pub(crate) fn with(cap: NonZeroUsize, in_flight: BTreeMap<NonZeroU32, u64>) -> Capacity {
        Capacity {
            cap,
            in_flight,
            refused: false,
        }
    }

    /// The thread limit of a tree in which no call has stated one: 16
    /// threads on every machine, so that a net launches the same wherever
    /// it runs.
    pub(crate) const DEFAULT_CAP: NonZeroUsize = NonZeroUsize::new(16).expect("16 is not 0");

    /// The capacity in threads.
    pub(crate) fn cap(&self) -> NonZeroUsize {
        self.cap
    }

    /// What is in use, exactly: how many functions are in flight on a
    /// thread at each `per_thread`, in increasing order of it.
    pub(crate) fn in_use(&self) -> &BTreeMap<NonZeroU32, u64> {
        &self.in_flight
    }

    /// Whether the system has refused a thread below the cap since a
    /// transition function was last counted out.
    pub(crate) fn is_refused(&self) -> bool {
        self.refused
    }

    /// Whether any transition function is in flight on a thread.
    pub(crate) fn is_busy(&self) -> bool {
        !self.in_flight.is_empty()
    }

    /// Whether a transition function of a transition with this `per_thread`
    /// can start now: its share and what is in use are no more than the
    /// cap, and no thread has been refused since a call was last counted
    /// out.
    pub(crate) fn fits(&self, per_thread: NonZeroU32) -> bool {
        if self.refused {
            return false;
        }
        let mut counts = self.in_flight.clone();
        *counts.entry(per_thread).or_default() += 1;
        within(self.cap, &counts)
    }

    /// Counts in a transition function of a transition with this
    /// `per_thread`, launched.
    pub(crate) fn take(&mut self, per_thread: NonZeroU32) {
        *self.in_flight.entry(per_thread).or_default() += 1;
    }

    /// Counts out a call of a transition function of a transition with this
    /// `per_thread`, its firing taken back to land or end: a thread refused
    /// before is tried again.
    pub(crate) fn release(&mut self, per_thread: NonZeroU32) {
        if let Some(count) = self.in_flight.get_mut(&per_thread) {
            *count -= 1;
            if *count == 0 {
                self.in_flight.remove(&per_thread);
            }
        }
        self.refused = false;
    }

    /// The system refused a thread below the cap while a transition
    /// function was in flight: no function that needs one starts until a
    /// function is counted out.
    pub(crate) fn refuse(&mut self) {
        self.refused = true;
    }

    /// Counts out the calls of `before` and counts in those of `after`:
    /// what a part of the net had in use before and after a call on it
    /// changed it. A thread refused before is tried again.
    pub(crate) fn recount(
        &mut self,
        before: &BTreeMap<NonZeroU32, u64>,
        after: &BTreeMap<NonZeroU32, u64>,
    ) {
        for (per_thread, &count) in before {
            if let Some(left) = self.in_flight.get_mut(per_thread) {
                *left = left.saturating_sub(count);
                if *left == 0 {
                    self.in_flight.remove(per_thread);
                }
            }
        }
        for (&per_thread, &count) in after.iter().filter(|(_, count)| **count > 0) {
            *self.in_flight.entry(per_thread).or_default() += count;
        }
        self.refused = false;
    }
}

/// Whether `Σ n / p ≤ cap` over `counts`, `n` functions at each
/// `per_thread` `p`: in whole numbers, as `Σ n · Π(other p) ≤ cap · Π p`,
/// of any size.
fn within(cap: NonZeroUsize, counts: &BTreeMap<NonZeroU32, u64>) -> bool {
    let mut used = Whole::from(0);
    for (&each, &count) in counts {
        let mut term = Whole::from(count);
        for &other in counts.keys().filter(|&&other| other != each) {
            term.times(u64::from(other.get()));
        }
        used.add(&term);
    }
    let mut room = Whole::from(cap.get() as u64);
    for &each in counts.keys() {
        room.times(u64::from(each.get()));
    }
    used.cmp(&room) != Ordering::Greater
}

/// A whole number of any size, in base 2⁶⁴, least significant first: the
/// little [`within`] needs, adding and multiplying by a `u64`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Whole(Vec<u64>);

impl From<u64> for Whole {
    fn from(n: u64) -> Whole {
        Whole(vec![n])
    }
}

impl Whole {
    /// This, times `by`.
    fn times(&mut self, by: u64) {
        let mut carry = 0_u128;
        for digit in &mut self.0 {
            let product = u128::from(*digit) * u128::from(by) + carry;
            *digit = product as u64;
            carry = product >> 64;
        }
        if carry > 0 {
            self.0.push(carry as u64);
        }
    }

    /// This, plus `other`.
    fn add(&mut self, other: &Whole) {
        if self.0.len() < other.0.len() {
            self.0.resize(other.0.len(), 0);
        }
        let mut carry = false;
        for (at, digit) in self.0.iter_mut().enumerate() {
            let (sum, over) = digit.overflowing_add(other.0.get(at).copied().unwrap_or(0));
            let (sum, again) = sum.overflowing_add(u64::from(carry));
            *digit = sum;
            carry = over || again;
        }
        if carry {
            self.0.push(1);
        }
    }

    /// Its digits with no leading zero.
    fn digits(&self) -> &[u64] {
        let len = self
            .0
            .iter()
            .rposition(|&digit| digit != 0)
            .map_or(0, |at| at + 1);
        &self.0[..len]
    }
}

impl PartialOrd for Whole {
    fn partial_cmp(&self, other: &Whole) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Whole {
    fn cmp(&self, other: &Whole) -> Ordering {
        let (left, right) = (self.digits(), other.digits());
        left.len()
            .cmp(&right.len())
            .then_with(|| left.iter().rev().cmp(right.iter().rev()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn n(value: u32) -> NonZeroU32 {
        NonZeroU32::new(value).expect("not zero")
    }

    fn cap(value: usize) -> NonZeroUsize {
        NonZeroUsize::new(value).expect("not zero")
    }

    /// How many calls at `per_thread` start, one after another, from
    /// nothing in flight.
    fn how_many(capacity: &mut Capacity, per_thread: NonZeroU32) -> u64 {
        let mut started = 0;
        while capacity.fits(per_thread) {
            capacity.take(per_thread);
            started += 1;
        }
        started
    }

    /// With 10 to a thread and 2 threads, 20 calls start and the 21st
    /// waits; at 1 to a thread, as many as the cap.
    #[test]
    fn a_cap_lets_as_many_calls_start_as_their_shares_allow() {
        let mut two = Capacity::new(cap(2));
        assert_eq!(how_many(&mut two, n(10)), 20);
        assert_eq!(two.in_use(), &BTreeMap::from([(n(10), 20)]));
        assert!(!two.fits(n(10)));
        assert!(!two.fits(n(1)), "a whole thread does not fit either");

        let mut three = Capacity::new(cap(3));
        assert_eq!(how_many(&mut three, n(1)), 3);
        let mut one = Capacity::new(cap(1));
        assert_eq!(how_many(&mut one, n(3)), 3);
    }

    /// Thirds and halves: 1/3 + 1/3 + 1/2 is 7/6, more than one thread,
    /// though each pair fits; and three thirds are exactly one, which fits.
    #[test]
    fn the_shares_are_summed_exactly() {
        let mut one = Capacity::new(cap(1));
        one.take(n(3));
        one.take(n(3));
        assert!(!one.fits(n(2)), "2/3 + 1/2 is more than 1");
        assert!(one.fits(n(3)), "3/3 is exactly 1");
        one.take(n(3));
        assert!(!one.fits(n(1_000_000)), "nothing more fits a full thread");

        // Sums floating point gets wrong: added one share at a time, a
        // hundredth would seem to leave no room for the hundredth call, and
        // a tenth for the twentieth in two threads.
        let mut hundredths = Capacity::new(cap(1));
        assert_eq!(how_many(&mut hundredths, n(100)), 100);
        let mut tenths = Capacity::new(cap(2));
        assert_eq!(how_many(&mut tenths, n(10)), 20);

        // Shares whose denominators multiply far past 2^128 still compare
        // exactly: at each of seven large primes `p`, `p` calls fill one
        // thread, so 7 of 8 are in use.
        let primes = [
            4_294_967_291,
            4_294_967_279,
            4_294_967_231,
            4_294_967_197,
            4_294_967_189,
            4_294_967_161,
            4_294_967_143,
        ];
        let mut eight = Capacity::new(cap(8));
        for prime in primes {
            eight.in_flight.insert(n(prime), u64::from(prime));
        }
        assert!(eight.fits(n(1)), "7 threads in use and 1 more fits 8");
        eight.take(n(1));
        assert!(!eight.fits(n(4_294_967_291)), "8 in use, nothing more");
        eight.release(n(4_294_967_291));
        assert!(eight.fits(n(4_294_967_291)), "one share freed, one fits");
    }

    /// A call counted out frees its share; a refused thread is a wait until
    /// then.
    #[test]
    fn a_release_frees_a_share_and_ends_a_refusal() {
        let mut two = Capacity::new(cap(2));
        two.take(n(1));
        assert!(two.is_busy());
        assert!(two.fits(n(1)));
        two.refuse();
        assert!(
            !two.fits(n(1)),
            "refused: a wait, as if the cap were reached"
        );
        assert!(!two.fits(n(5)));
        two.release(n(1));
        assert!(!two.is_busy());
        assert!(two.fits(n(1)), "a call counted out: try again");
        assert_eq!(two.in_use(), &BTreeMap::new());
        assert_eq!(two.cap(), cap(2));
    }

    #[test]
    fn whole_numbers_add_multiply_and_compare() {
        let mut big = Whole::from(u64::MAX);
        big.times(u64::MAX);
        // (2^64 - 1)^2 = 2^128 - 2^65 + 1
        assert_eq!(big.0, [1, u64::MAX - 1]);
        big.add(&Whole::from(u64::MAX));
        assert_eq!(big.0, [0, u64::MAX]);
        big.add(&Whole(vec![0, 1]));
        assert_eq!(big.0, [0, 0, 1]);
        assert!(big > Whole::from(u64::MAX));
        assert!(Whole(vec![5, 0, 0]) == Whole(vec![5, 0, 0]));
        assert_eq!(Whole(vec![5, 0, 0]).cmp(&Whole::from(5)), Ordering::Equal);
        assert!(Whole(vec![0, 2]) > Whole(vec![u64::MAX, 1]));
    }
}
