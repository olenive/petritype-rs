//! The loaded net's capacity in threads as the wire tells it (PROTOCOL.md
//! §5, §6.3): the cap `load` stated, and what the library has in use in the
//! loaded net and every net inside it (`Net::threads_in_use`). The library
//! counts a call from its launch to the moment it tells how the call ended,
//! so what it has in use follows from the lines told before it, and the
//! runner keeps no count of its own.

use std::collections::BTreeMap;
use std::num::NonZeroU32;

use petritype::{Net, TransitionId};

use crate::protocol;

/// The capacity in threads, and what the library had in use when it was
/// read: of the loaded net and every net inside it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Room {
    threads: u64,
    in_use: BTreeMap<NonZeroU32, u64>,
}

impl Room {
    /// A cap of `threads` threads beside what `net`, the loaded net, has in
    /// use now.
    pub(super) fn of(threads: u64, net: &Net) -> Room {
        Room {
            threads,
            in_use: net.threads_in_use(),
        }
    }

    /// What is in use, as `[per_thread, count]` pairs in ascending
    /// `per_thread`, none at 0.
    pub(super) fn in_use(&self) -> Vec<(u32, u64)> {
        self.in_use
            .iter()
            .map(|(per_thread, count)| (per_thread.get(), *count))
            .collect()
    }

    /// As the wire writes it.
    pub(super) fn wire(&self) -> protocol::Capacity {
        protocol::Capacity {
            threads: self.threads,
            in_use: self.in_use(),
        }
    }

    /// Whether a transition waits for a thread: `firable`, its tokens free
    /// (`degree` above 0), and its transition function, which needs one
    /// unless `no_thread` says it runs inline, async or waits for its
    /// launch, does not fit what is left of the cap with `per_thread`
    /// calls to a thread.
    pub(super) fn waits(
        &self,
        no_thread: bool,
        per_thread: u32,
        firable: bool,
        degree: u32,
    ) -> bool {
        if no_thread || !firable || degree == 0 {
            return false;
        }
        let per_thread = NonZeroU32::new(per_thread).unwrap_or(NonZeroU32::MIN);
        !fits_beside(self.threads, &self.in_use, per_thread)
    }
}

/// Whether one more call of a transition function counted `per_thread`
/// to a thread fits a cap of `threads` beside `in_use`,
/// how many functions are on threads at each `per_thread`: `Σ n / p + 1 /
/// per_thread ≤ threads`, exactly.
pub(super) fn fits_beside(
    threads: u64,
    in_use: &BTreeMap<NonZeroU32, u64>,
    per_thread: NonZeroU32,
) -> bool {
    let mut counts: BTreeMap<u64, u64> = in_use
        .iter()
        .map(|(each, count)| (u64::from(each.get()), *count))
        .collect();
    *counts.entry(u64::from(per_thread.get())).or_default() += 1;
    within(threads, &counts)
}

/// The `per_thread` of `transition` of `net`, or `None` for an inline or an
/// async one, whose transition function runs on no thread of its own.
pub(super) fn share(net: &Net, transition: TransitionId) -> Option<NonZeroU32> {
    let (_, info) = net.transitions().nth(transition.index() as usize)?;
    if info.runs != petritype::Runs::Thread {
        return None;
    }
    Some(NonZeroU32::new(info.per_thread).unwrap_or(NonZeroU32::MIN))
}

/// Whether `Σ n / p ≤ cap` over `counts`, `n` functions at each `p`: in
/// whole numbers, as `Σ n · Π(other p) ≤ cap · Π p`, of any size.
fn within(cap: u64, counts: &BTreeMap<u64, u64>) -> bool {
    let mut used = Whole::from(0);
    for (&each, &count) in counts {
        let mut term = Whole::from(count);
        for &other in counts.keys().filter(|&&other| other != each) {
            term.times(other);
        }
        used.add(&term);
    }
    let mut room = Whole::from(cap);
    for &each in counts.keys() {
        room.times(each);
    }
    used.at_most(&room)
}

/// A whole number of any size, in base 2³², least significant first: what
/// [`within`] needs, adding and multiplying by a `u64`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Whole(Vec<u32>);

impl Whole {
    fn from(value: u64) -> Whole {
        let mut whole = Whole(vec![value as u32, (value >> 32) as u32]);
        whole.trim();
        whole
    }

    fn trim(&mut self) {
        while self.0.last() == Some(&0) {
            self.0.pop();
        }
    }

    fn add(&mut self, other: &Whole) {
        let mut carry = 0_u64;
        for index in 0..self.0.len().max(other.0.len()) {
            let sum = u64::from(self.0.get(index).copied().unwrap_or(0))
                + u64::from(other.0.get(index).copied().unwrap_or(0))
                + carry;
            if index < self.0.len() {
                self.0[index] = sum as u32;
            } else {
                self.0.push(sum as u32);
            }
            carry = sum >> 32;
        }
        if carry > 0 {
            self.0.push(carry as u32);
        }
    }

    fn times(&mut self, by: u64) {
        let (low, high) = (by & 0xffff_ffff, by >> 32);
        let mut product = self.times_word(low);
        if high > 0 {
            let mut upper = self.times_word(high);
            upper.0.insert(0, 0);
            product.add(&upper);
        }
        product.trim();
        *self = product;
    }

    fn times_word(&self, word: u64) -> Whole {
        let mut carry = 0_u64;
        let mut out = Vec::with_capacity(self.0.len() + 1);
        for &digit in &self.0 {
            let product = u64::from(digit) * word + carry;
            out.push(product as u32);
            carry = product >> 32;
        }
        if carry > 0 {
            out.push(carry as u32);
        }
        Whole(out)
    }

    fn at_most(&self, other: &Whole) -> bool {
        if self.0.len() != other.0.len() {
            return self.0.len() < other.0.len();
        }
        for (mine, theirs) in self.0.iter().rev().zip(other.0.iter().rev()) {
            if mine != theirs {
                return mine < theirs;
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn counts(each: &[(u64, u64)]) -> BTreeMap<u64, u64> {
        each.iter().copied().collect()
    }

    #[test]
    fn a_call_fits_while_the_shares_add_up_to_no_more_than_the_cap() {
        assert!(within(1, &counts(&[(1, 1)])));
        assert!(!within(1, &counts(&[(1, 2)])));
        assert!(within(2, &counts(&[(1, 1), (2, 2)])), "1 + 2/2 = 2");
        assert!(!within(2, &counts(&[(1, 1), (2, 3)])), "1 + 3/2 > 2");
        assert!(within(1, &counts(&[(3, 3)])), "three thirds make one");
        assert!(!within(1, &counts(&[(3, 2), (2, 1)])), "2/3 + 1/2 > 1");
    }

    #[test]
    fn shares_of_any_size_are_compared_exactly() {
        let big = u64::from(u32::MAX);
        let many = counts(&[(big, big), (big - 2, big - 2), (big - 4, 1)]);
        assert!(!within(2, &many), "1 + 1 + a sliver is more than 2");
        assert!(within(3, &many));
    }
}
