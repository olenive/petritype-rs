//! The thread limit, and the calls on threads counted against it.
//!
//! A tree of nets, the outermost net and every net inside it at any depth,
//! has one thread limit and one count, its threads in use, both kept on the
//! clock the tree shares, so that every net of the tree reads and judges by
//! the same: the outermost net, a net a scope lends, beside the other nets
//! of its token too, and a net inside reached only to read. A launching
//! call, a `fire`, a `step`, a press or a run, on any net of the tree, may
//! state the limit, a whole number of threads, which is then in force in
//! the whole tree until another call states one, and
//! [`Net::set_thread_limit`](crate::Net::set_thread_limit) states one and
//! launches nothing; a call that states none is judged by the one in force,
//! 16 where none was ever stated. Each call of a transition function on a
//! thread anywhere in the tree uses `1 / per_thread` of it, `per_thread`
//! being its transition's
//! ([`TransitionBuilder::per_thread`](crate::TransitionBuilder::per_thread)),
//! from the launch of its try until the net records how the try ended, and
//! for a function the engine abandoned until the net tells its return; an
//! inline or async function uses none. Each such call is a [`Counted`],
//! kept with its firing, then with its abandoned function, so the count
//! changes only at those moments, never as a function returns. A net that
//! leaves the tree with its token takes the calls it counts into a tree of
//! its own, one that enters a tree brings its own in, and one dropped takes
//! its own out. A firing whose function needs a thread launches only when
//! its share, added to what is in use, is no more than the limit. The sum
//! is a sum of fractions, compared exactly in whole numbers, never in
//! floating point. Where the system refuses a thread to a launch anywhere
//! in the tree while a call counts, the limit is reached for the whole tree
//! until a call's share is given back anywhere in it
//! ([`Net::thread_refused`](crate::Net::thread_refused)).

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::num::{NonZeroU32, NonZeroUsize};
use std::sync::{Arc, Mutex, PoisonError};

use crate::clock::SharedClock;
use crate::error::PathStep;
use crate::ids::{FiringId, PlaceId, TokenId, TransitionId};
use crate::place::Arrival;
use crate::waiting::{HolderState, WaitingHolder};

/// How many calls of transition functions are on threads at each
/// `per_thread`, none at 0.
pub(crate) type InUse = BTreeMap<NonZeroU32, u64>;

/// Where a net stands in the walk down its tree: each step from the outermost
/// net to it. The order of these is the order the walk comes to the nets in, a
/// net before the nets inside it, while no token on the way moves; where a
/// firing moves one whose net has a firing in flight, it is noted anew
/// ([`Net::restand`](crate::Net)).
pub(crate) type Stands = Vec<Stand>;

/// One step of the way from the outermost net to a net ([`Stands`]). Compared
/// by where it is in the walk alone, which the names beside that follow from.
#[derive(Debug, Clone)]
pub(crate) struct Stand {
    /// The place, which comes by its declaration, and its name.
    place: PlaceId,
    place_name: Arc<str>,
    /// Whether a firing has taken the token: it comes after those still in the
    /// place. Noted only where what is ahead is named.
    taken: bool,
    /// When the token arrived there, and which of its nets this is: 0 and 0
    /// for a subnet.
    arrival: Arrival,
    which: usize,
    /// The token and the name its net has in it, `None` for no name; `None`
    /// for a subnet.
    token: Option<(TokenId, Option<Arc<str>>)>,
}

impl Stand {
    /// The step into the subnet of the subnet place `place`, called `name`.
    pub(crate) fn subnet(place: PlaceId, name: &Arc<str>) -> Stand {
        Stand {
            place,
            place_name: Arc::clone(name),
            taken: false,
            arrival: Arrival(0),
            which: 0,
            token: None,
        }
    }

    /// The step into the net called `net`, the `which`th of the token `token`,
    /// which came `arrival` into the place `place`.
    pub(crate) fn token(
        (place, name): (PlaceId, &Arc<str>),
        (token, arrival): (TokenId, Arrival),
        (which, net): (usize, &str),
    ) -> Stand {
        Stand {
            place,
            place_name: Arc::clone(name),
            taken: false,
            arrival,
            which,
            token: Some((token, (!net.is_empty()).then(|| Arc::from(net)))),
        }
    }

    /// The same, a firing having taken the token.
    pub(crate) fn taken(self) -> Stand {
        Stand {
            taken: true,
            ..self
        }
    }

    /// Whether the two are one step, their names among it.
    pub(crate) fn is_same(&self, other: &Stand) -> bool {
        self == other
            && self.token == other.token
            && Arc::ptr_eq(&self.place_name, &other.place_name)
    }

    fn in_the_walk(&self) -> (PlaceId, bool, Arrival, usize) {
        (self.place, self.taken, self.arrival, self.which)
    }

    /// This step, as a path has it.
    pub(crate) fn step(&self) -> PathStep {
        match &self.token {
            None => PathStep::Subnet { place: self.place },
            Some((token, net)) => PathStep::Token {
                place: self.place,
                token: *token,
                net: net.as_deref().unwrap_or_default().to_owned(),
            },
        }
    }

    /// Where the step leads, in words.
    fn said(&self) -> String {
        let token = self.token.as_ref();
        let token = token.map(|(token, net)| (*token, net.as_deref().unwrap_or_default()));
        step_said(&self.place_name, token)
    }
}

impl PartialEq for Stand {
    fn eq(&self, other: &Stand) -> bool {
        self.in_the_walk() == other.in_the_walk()
    }
}

impl Eq for Stand {}

impl PartialOrd for Stand {
    fn partial_cmp(&self, other: &Stand) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Stand {
    fn cmp(&self, other: &Stand) -> Ordering {
        self.in_the_walk().cmp(&other.in_the_walk())
    }
}

/// The way from the outermost net down to a net that stands at `stands`.
pub(crate) fn way_to(stands: &[Stand]) -> Vec<PathStep> {
    stands.iter().map(Stand::step).collect()
}

/// Where a net that stands at `stands` is, said after words about it,
/// innermost first, as [`Net::where_said`](crate::Net) says a path.
pub(crate) fn said_where(stands: &[Stand]) -> String {
    stands.iter().rev().map(Stand::said).collect()
}

/// One step of a way, said: into the net of that name of that token of the
/// place `place`, or into its subnet.
pub(crate) fn step_said(place: &str, token: Option<(TokenId, &str)>) -> String {
    match token {
        Some((token, "")) => format!(" (in the net of token {token} of place {place:?})"),
        Some((token, net)) => {
            format!(" (in the net {net:?} of token {token} of place {place:?})")
        }
        None => format!(" (in the net of the subnet place {place:?})"),
    }
}

/// Whose call on a thread a tree counts: what a net that waits for a thread
/// tells of the firing that has it, which may be of a net around it that no
/// net inside sees.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Call {
    /// Its transition's `per_thread`.
    pub(crate) per_thread: NonZeroU32,
    /// The firing, in its net.
    pub(crate) firing: FiringId,
    /// Its transition, and its name there.
    pub(crate) transition: TransitionId,
    pub(crate) name: String,
    /// What the library's words call its net.
    pub(crate) net: String,
    /// Where its net stands in the walk down its tree while its firing is in
    /// flight, and stood as it ended.
    pub(crate) stands: Stands,
    /// Whether the engine abandoned the function.
    pub(crate) abandoned: bool,
    /// Whether the firing's cancel was asked, the firing still in flight.
    pub(crate) cancel_asked: bool,
}

impl Call {
    /// Its firing, as what a launch that waits for a thread names, of a net that
    /// no way down leads to.
    pub(crate) fn holder(&self) -> WaitingHolder {
        WaitingHolder {
            firing: self.firing,
            transition: self.transition,
            name: self.name.clone(),
            path: None,
            state: HolderState::InFlight,
            cancel_asked: self.cancel_asked,
        }
    }
}

/// One call of a transition function on a thread, counted in its tree's
/// count from the moment this is made until it is dropped: kept with its
/// firing in flight, then, for a function the engine abandons, with the
/// abandoned function until its return is told. Moved with its net into
/// another tree.
pub(crate) struct Counted {
    /// The tree it is counted in, and its number there.
    tree: Mutex<(Arc<SharedClock>, u64)>,
    per_thread: NonZeroU32,
}

impl Counted {
    /// `call`, counted in `tree` from now.
    pub(crate) fn new(tree: &Arc<SharedClock>, call: Call) -> Counted {
        let per_thread = call.per_thread;
        let number = tree.count_in(call);
        Counted {
            tree: Mutex::new((Arc::clone(tree), number)),
            per_thread,
        }
    }

    /// Its transition's `per_thread`.
    pub(crate) fn per_thread(&self) -> NonZeroU32 {
        self.per_thread
    }

    /// Notes that its net stands at `stands`, its token having moved.
    pub(crate) fn stand(&self, stands: &Stands) {
        let counted_in = self.tree.lock().unwrap_or_else(PoisonError::into_inner);
        counted_in.0.stand_call(counted_in.1, stands);
    }

    /// Notes that the cancel of its firing was asked.
    pub(crate) fn ask_cancel(&self) {
        let counted_in = self.tree.lock().unwrap_or_else(PoisonError::into_inner);
        counted_in.0.ask_cancel_of(counted_in.1);
    }

    /// Counted in `tree` from now, out of the tree it was counted in, its
    /// net having moved there. Nothing changes where it is counted there
    /// already.
    pub(crate) fn move_to(&self, tree: &Arc<SharedClock>) {
        let mut counted_in = self.tree.lock().unwrap_or_else(PoisonError::into_inner);
        if Arc::ptr_eq(&counted_in.0, tree) {
            return;
        }
        if let Some(call) = counted_in.0.count_out(counted_in.1) {
            *counted_in = (Arc::clone(tree), tree.count_in(call));
        }
    }
}

impl std::fmt::Debug for Counted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Counted")
            .field("per_thread", &self.per_thread)
            .finish_non_exhaustive()
    }
}

impl Drop for Counted {
    fn drop(&mut self) {
        let (tree, number) = self.tree.get_mut().unwrap_or_else(PoisonError::into_inner);
        tree.count_out(*number);
    }
}

/// What a launching call judges its launches by: the thread limit it was
/// begun with, and its tree's threads in use and refusal, read afresh at
/// every question, so that a launch anywhere in the tree, a landing and a
/// told return count as they are made.
#[derive(Clone)]
pub(crate) struct ThreadLimit {
    /// The thread limit.
    limit: NonZeroUsize,
    /// The clock of the tree, which keeps its count.
    tree: Arc<SharedClock>,
}

impl ThreadLimit {
    /// What a call judges by in `tree` with a thread limit of `limit`.
    pub(crate) fn of(limit: NonZeroUsize, tree: Arc<SharedClock>) -> ThreadLimit {
        ThreadLimit { limit, tree }
    }

    /// The thread limit of a tree in which no call has stated one: 16
    /// threads on every machine, so that a net launches the same wherever
    /// it runs.
    pub(crate) const DEFAULT: NonZeroUsize = NonZeroUsize::new(16).expect("16 is not 0");

    /// The thread limit.
    pub(crate) fn limit(&self) -> NonZeroUsize {
        self.limit
    }

    /// The threads in use in the tree, exactly: how many functions are on a
    /// thread at each `per_thread`, in increasing order of it.
    pub(crate) fn in_use(&self) -> InUse {
        self.tree.in_use()
    }

    /// Whether the system has refused a thread in the tree since a call's
    /// share was last given back there.
    pub(crate) fn is_refused(&self) -> bool {
        self.tree.thread_refused()
    }

    /// Whether any transition function in the tree is on a thread.
    pub(crate) fn is_busy(&self) -> bool {
        !self.in_use().is_empty()
    }

    /// Whether a transition function of a transition with this `per_thread`
    /// can start now: its share and what is in use are no more than the
    /// limit, and no thread has been refused since a call's share was last
    /// given back.
    pub(crate) fn fits(&self, per_thread: NonZeroU32) -> bool {
        !self.is_refused() && fits(self.limit, self.in_use(), per_thread)
    }

    /// The system refused a thread while a transition function was on one:
    /// no function in the tree that needs one starts until a call's share is
    /// given back.
    pub(crate) fn refuse(&self) {
        self.tree.set_thread_refused(true);
    }
}

impl std::fmt::Debug for ThreadLimit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ThreadLimit")
            .field("limit", &self.limit)
            .field("in_use", &self.in_use())
            .field("refused", &self.is_refused())
            .finish()
    }
}

/// The thread limit of a tree beside the calls on threads that a net of it
/// and the nets inside it do not count, a firing's of a net around it, as
/// they stood when they were read
/// ([`Net::threads_elsewhere`](crate::Net)).
pub(crate) struct ThreadsElsewhere {
    pub(crate) limit: NonZeroUsize,
    pub(crate) in_use: InUse,
    /// Whether the system refused a thread, and no share is given back.
    pub(crate) refused: bool,
}

impl ThreadsElsewhere {
    /// Whether a function of a transition with this `per_thread` can start
    /// beside them, as [`ThreadLimit::fits`] says of every call counted.
    pub(crate) fn fits(&self, per_thread: NonZeroU32) -> bool {
        !self.refused && fits(self.limit, self.in_use.clone(), per_thread)
    }
}

/// Whether one more call at `per_thread` fits `limit` beside `in_use`.
fn fits(limit: NonZeroUsize, mut in_use: InUse, per_thread: NonZeroU32) -> bool {
    *in_use.entry(per_thread).or_default() += 1;
    within(limit, &in_use)
}

/// Whether `Σ n / p ≤ limit` over `counts`, `n` functions at each
/// `per_thread` `p`: in whole numbers, as `Σ n · Π(other p) ≤ limit · Π p`,
/// of any size.
fn within(limit: NonZeroUsize, counts: &BTreeMap<NonZeroU32, u64>) -> bool {
    let mut used = Whole::from(0);
    for (&each, &count) in counts {
        let mut term = Whole::from(count);
        for &other in counts.keys().filter(|&&other| other != each) {
            term.times(u64::from(other.get()));
        }
        used.add(&term);
    }
    let mut room = Whole::from(limit.get() as u64);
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

    fn limit(value: usize) -> NonZeroUsize {
        NonZeroUsize::new(value).expect("not zero")
    }

    /// How many calls at `per_thread` start, one after another, beside
    /// `in_use`, each counted in as it starts.
    fn how_many(limit: NonZeroUsize, in_use: &mut InUse, per_thread: NonZeroU32) -> u64 {
        let mut started = 0;
        while fits(limit, in_use.clone(), per_thread) {
            *in_use.entry(per_thread).or_default() += 1;
            started += 1;
        }
        started
    }

    /// With 10 to a thread and 2 threads, 20 calls start and the 21st
    /// waits; at 1 to a thread, as many as the limit.
    #[test]
    fn a_limit_lets_as_many_calls_start_as_their_shares_allow() {
        let mut two = InUse::new();
        assert_eq!(how_many(limit(2), &mut two, n(10)), 20);
        assert_eq!(two, BTreeMap::from([(n(10), 20)]));
        assert!(!fits(limit(2), two.clone(), n(10)));
        assert!(
            !fits(limit(2), two, n(1)),
            "a whole thread does not fit either"
        );

        assert_eq!(how_many(limit(3), &mut InUse::new(), n(1)), 3);
        assert_eq!(how_many(limit(1), &mut InUse::new(), n(3)), 3);
    }

    /// Thirds and halves: 1/3 + 1/3 + 1/2 is 7/6, more than one thread,
    /// though each pair fits; and three thirds are exactly one, which fits.
    #[test]
    fn the_shares_are_summed_exactly() {
        let mut one = BTreeMap::from([(n(3), 2)]);
        assert!(
            !fits(limit(1), one.clone(), n(2)),
            "2/3 + 1/2 is more than 1"
        );
        assert!(fits(limit(1), one.clone(), n(3)), "3/3 is exactly 1");
        one.insert(n(3), 3);
        assert!(
            !fits(limit(1), one, n(1_000_000)),
            "nothing more fits a full thread"
        );

        // Sums floating point gets wrong: added one share at a time, a
        // hundredth would seem to leave no room for the hundredth call, and
        // a tenth for the twentieth in two threads.
        assert_eq!(how_many(limit(1), &mut InUse::new(), n(100)), 100);
        assert_eq!(how_many(limit(2), &mut InUse::new(), n(10)), 20);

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
        let mut eight: InUse = primes
            .iter()
            .map(|&prime| (n(prime), u64::from(prime)))
            .collect();
        assert!(
            fits(limit(8), eight.clone(), n(1)),
            "7 threads in use and 1 more fits 8"
        );
        eight.insert(n(1), 1);
        assert!(
            !fits(limit(8), eight.clone(), n(4_294_967_291)),
            "8 in use, nothing more"
        );
        *eight.get_mut(&n(4_294_967_291)).unwrap() -= 1;
        assert!(
            fits(limit(8), eight, n(4_294_967_291)),
            "one share freed, one fits"
        );
    }

    /// A call is counted in its tree while it is kept, moves with it to
    /// another tree, and is counted out as it is dropped; a refusal holds
    /// back every launch until a share is given back.
    #[test]
    fn a_counted_call_is_in_its_tree_s_count_while_it_is_kept() {
        let tree = Arc::new(SharedClock::for_test());
        let other = Arc::new(SharedClock::for_test());
        let two = ThreadLimit::of(limit(2), Arc::clone(&tree));
        let call = |firing| Call {
            per_thread: n(1),
            firing: FiringId::new(firing),
            transition: TransitionId::new(0),
            name: String::from("Work"),
            net: String::from("shop"),
            stands: Stands::new(),
            abandoned: false,
            cancel_asked: false,
        };
        let first = Counted::new(&tree, call(1));
        assert!(two.is_busy());
        assert!(two.fits(n(1)));
        let second = Counted::new(&tree, call(2));
        assert_eq!(tree.first_call(), Some(call(1)), "the first of one net's");
        assert!(!two.fits(n(1)), "two calls in use of two");
        second.move_to(&other);
        assert_eq!(tree.in_use(), BTreeMap::from([(n(1), 1)]));
        assert_eq!(other.in_use(), BTreeMap::from([(n(1), 1)]));
        assert_eq!(other.first_call(), Some(call(2)));
        two.refuse();
        assert!(
            !two.fits(n(1)),
            "refused: a wait, as if the limit were reached"
        );
        tree.set_thread_refused(false);
        assert!(two.fits(n(1)), "a share given back: try again");
        drop(first);
        drop(second);
        assert!(!two.is_busy());
        assert!(other.in_use().is_empty());
        assert_eq!(two.limit(), limit(2));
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
