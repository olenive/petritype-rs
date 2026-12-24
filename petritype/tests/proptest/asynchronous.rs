//! Property tests for async functions: random action sequences over a net
//! whose async function runs on an executor polled by hand on the test's
//! own thread, so that every interleaving is the test's to choose and none
//! depends on the machine.
//!
//! The function waits for the test's decision for each call: land, fail,
//! or land having moved its read loan out of its future. Between decisions
//! the sequence fires, steps, polls the executor, moves real time past the
//! limit, catches up, cancels what is in flight, has the executor let go of
//! every task, drops the loans moved out, puts tokens in, and takes the
//! spawner off and gives it back. After every action:
//!
//! - every token is in its place, out, or held by a firing not ended;
//! - nothing is ever abandoned: a function polled on the calling thread is
//!   never inside a step while the net is called, so a stop drops it;
//! - a launch, and a catch-up, which launches a try due, is refused only
//!   for want of a spawner, and only without one;
//! - while a loan moved out of its future is held, the token it is of stays
//!   in use, and the net's kept answers agree with fresh ones throughout
//!   (`check_kept_answers`), the moment the last loan is dropped included.
//!
//! Drained at the end, the net is at rest with every token accounted for
//! and the token read free.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use proptest::prelude::*;

use petritype::{
    AskFiring, Clock, FiringInfo, Lent, Loan, ManualTime, Net, NetBuilder, NetError, PlaceRef,
    ReadArc, ReadLoan, TakeArc, Timing, TransitionId,
};

use crate::common::{config, start_time};
use crate::support::executors::ByHand;

/// What the test decides one call of the function does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Act {
    Land,
    Fail,
    /// Lands, having moved its read loan out of its future.
    Leak,
}

#[derive(Debug)]
struct Planned;

impl std::fmt::Display for Planned {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("planned to fail")
    }
}

impl std::error::Error for Planned {}

/// The calls of the function, each waiting for its decision, and the loans
/// moved out of their futures.
#[derive(Default)]
struct Hub {
    state: Mutex<HubState>,
}

#[derive(Default)]
struct HubState {
    calls: Vec<Call>,
    leaked: Vec<ReadLoan<u32>>,
}

struct Call {
    act: Option<Act>,
    waker: Option<Waker>,
    /// Its future was dropped before it was decided: stopped.
    gone: bool,
}

impl Hub {
    fn lock(&self) -> std::sync::MutexGuard<'_, HubState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A call waiting for its decision.
    fn call(self: &Arc<Self>) -> Decision {
        let mut state = self.lock();
        state.calls.push(Call {
            act: None,
            waker: None,
            gone: false,
        });
        Decision {
            hub: Arc::clone(self),
            at: state.calls.len() - 1,
        }
    }

    /// Decides the `pick`th call still waiting, if any waits.
    fn decide(&self, pick: usize, act: Act) {
        let waker = {
            let mut state = self.lock();
            let waiting: Vec<usize> = (0..state.calls.len())
                .filter(|&at| state.calls[at].act.is_none() && !state.calls[at].gone)
                .collect();
            if waiting.is_empty() {
                return;
            }
            let call = &mut state.calls[waiting[pick % waiting.len()]];
            call.act = Some(act);
            call.waker.take()
        };
        if let Some(waker) = waker {
            waker.wake();
        }
    }

    /// Decides every call still waiting.
    fn decide_all(&self, act: Act) {
        loop {
            let waiting = self
                .lock()
                .calls
                .iter()
                .any(|call| call.act.is_none() && !call.gone);
            if !waiting {
                return;
            }
            self.decide(0, act);
        }
    }

    fn leak(&self, loan: ReadLoan<u32>) {
        self.lock().leaked.push(loan);
    }

    fn leaked(&self) -> usize {
        self.lock().leaked.len()
    }

    fn drop_leaked(&self) {
        let leaked = std::mem::take(&mut self.lock().leaked);
        drop(leaked);
    }
}

/// One call's wait for its decision.
struct Decision {
    hub: Arc<Hub>,
    at: usize,
}

impl Future for Decision {
    type Output = Act;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Act> {
        let mut state = self.hub.lock();
        let call = &mut state.calls[self.at];
        match call.act {
            Some(act) => Poll::Ready(act),
            None => {
                call.waker = Some(cx.waker().clone());
                Poll::Pending
            }
        }
    }
}

impl Drop for Decision {
    fn drop(&mut self) {
        let mut state = self.hub.lock();
        let call = &mut state.calls[self.at];
        if call.act.is_none() {
            call.gone = true;
        }
    }
}

struct Shop {
    net: Net,
    inbox: PlaceRef<u32>,
    config: PlaceRef<u32>,
    out: PlaceRef<u32>,
    swap: TransitionId,
    hand: ManualTime,
    hub: Arc<Hub>,
    by_hand: ByHand,
}

fn shop(tokens: u32, auto_concurrency: u32, tries: u32) -> Shop {
    let hub = Arc::new(Hub::default());
    let hand = ManualTime::new(start_time());
    let mut b = NetBuilder::new();
    b.clock(Clock::real().source(hand.clone()));
    let inbox = b.place::<u32>("Inbox");
    let config = b.place::<u32>("Config");
    let out = b.place::<u32>("Out");
    b.port(inbox);
    b.seed(inbox, 0..tokens);
    b.seed(config, [1]);
    let calls = Arc::clone(&hub);
    let mut fetch = b.transition_async(
        "Fetch",
        (
            TakeArc::new(inbox).named("n"),
            ReadArc::new(config).named("config"),
            AskFiring,
        ),
        (out.named("out").passing_on("n"),),
        move |n: Loan<u32>, config: ReadLoan<u32>, _: FiringInfo| {
            let hub = Arc::clone(&calls);
            async move {
                match hub.call().await {
                    Act::Land => Ok((n.pass_on(),)),
                    Act::Fail => Err(Planned),
                    Act::Leak => {
                        hub.leak(config);
                        Ok((n.pass_on(),))
                    }
                }
            }
        },
    );
    fetch
        .auto_concurrency(auto_concurrency)
        .real_time_limit(Duration::from_secs(5));
    if tries > 1 {
        fetch
            .tries(tries)
            .wait_between_tries(Timing::after(Duration::ZERO));
    }
    let swap = b
        .transition(
            "Swap",
            (TakeArc::new(config).named("config"),),
            (config.named("back").passing_on("config"),),
            |config: Lent<u32>| (config.pass_on(),),
        )
        .inline()
        .id();
    let mut net = b.build().expect("a well-formed net");
    net.check_kept_answers(true);
    let by_hand = ByHand::new();
    net.set_spawner(by_hand.spawner()).expect("outermost");
    Shop {
        net,
        inbox,
        config,
        out,
        swap,
        hand,
        hub,
        by_hand,
    }
}

#[derive(Debug, Clone)]
enum Op {
    Fire,
    Step,
    Poll,
    Decide(usize, Act),
    MoveOn(u64),
    CatchUp,
    CancelInFlight,
    LetGo,
    DropLeaked,
    Put,
    ClearSpawner,
    SetSpawner,
}

fn act() -> impl Strategy<Value = Act> {
    prop_oneof![Just(Act::Land), Just(Act::Fail), Just(Act::Leak)]
}

fn op() -> impl Strategy<Value = Op> {
    prop_oneof![
        4 => Just(Op::Fire),
        2 => Just(Op::Step),
        5 => Just(Op::Poll),
        5 => (0usize..4, act()).prop_map(|(pick, act)| Op::Decide(pick, act)),
        2 => (0u64..8).prop_map(Op::MoveOn),
        3 => Just(Op::CatchUp),
        1 => Just(Op::CancelInFlight),
        1 => Just(Op::LetGo),
        2 => Just(Op::DropLeaked),
        1 => Just(Op::Put),
        1 => Just(Op::ClearSpawner),
        1 => Just(Op::SetSpawner),
    ]
}

/// What every action must leave true.
fn check(s: &Shop, total: usize) -> Result<(), TestCaseError> {
    let net = &s.net;
    let held = usize::try_from(net.counts().unended()).expect("small");
    prop_assert_eq!(
        net.count(s.inbox.id()) + net.count(s.out.id()) + held,
        total,
        "every token is in its place, out, or held by a firing not ended"
    );
    prop_assert!(net.abandoned().is_empty(), "nothing is abandoned");
    prop_assert_eq!(net.count(s.config.id()), 1);
    if s.hub.leaked() > 0 {
        prop_assert_eq!(
            net.transition_status(s.swap).unwrap().enabling_degree,
            0,
            "a loan moved out keeps its token in use"
        );
    }
    Ok(())
}

/// A launching call's answer: refused only for want of a spawner, and only
/// without one.
fn launched<T>(answer: Result<T, NetError>, spawner: bool) -> Result<(), TestCaseError> {
    match answer {
        Ok(_) => Ok(()),
        Err(NetError::NoSpawner(_)) if !spawner => Ok(()),
        Err(error) => Err(TestCaseError::fail(format!(
            "refused with a spawner {spawner}: {error}"
        ))),
    }
}

fn run(tokens: u32, auto_concurrency: u32, tries: u32, ops: Vec<Op>) -> Result<(), TestCaseError> {
    let mut s = shop(tokens, auto_concurrency, tries);
    let mut total = tokens as usize;
    let mut spawner = true;
    for op in ops {
        match op {
            Op::Fire => launched(s.net.fire(None), spawner)?,
            Op::Step => launched(s.net.step(), spawner)?,
            Op::Poll => {
                s.by_hand.run_until_stalled();
            }
            Op::Decide(pick, act) => s.hub.decide(pick, act),
            Op::MoveOn(secs) => s.hand.move_on(Duration::from_secs(secs)),
            // Refused, as a launch is, for a try due with no spawner.
            Op::CatchUp => match s.net.catch_up() {
                Ok(ended) => {
                    for firing in ended {
                        prop_assert!(firing.outcome().is_some(), "{firing:?} ended");
                    }
                }
                refused => launched(refused, spawner)?,
            },
            Op::CancelInFlight => {
                for firing in s.net.cancel_in_flight() {
                    prop_assert!(firing.outcome().is_some(), "{firing:?} ended");
                }
            }
            Op::LetGo => s.by_hand.let_go_of_all(),
            Op::DropLeaked => s.hub.drop_leaked(),
            Op::Put => {
                s.net.put(s.inbox, 100);
                total += 1;
            }
            Op::ClearSpawner => {
                s.net.clear_spawner().expect("outermost");
                spawner = false;
            }
            Op::SetSpawner => {
                s.net.set_spawner(s.by_hand.spawner()).expect("outermost");
                spawner = true;
            }
        }
        check(&s, total)?;
    }

    // Drained: everything decided and run, the loans moved out dropped.
    s.net.set_spawner(s.by_hand.spawner()).expect("outermost");
    for _ in 0..(4 * (total + 4)) {
        s.by_hand.run_until_stalled();
        s.hub.decide_all(Act::Land);
        s.by_hand.run_until_stalled();
        s.hub.drop_leaked();
        s.net.catch_up().unwrap();
        check(&s, total)?;
        if s.net.counts().unended() == 0 && s.by_hand.tasks() == 0 {
            break;
        }
    }
    prop_assert_eq!(s.net.counts().unended(), 0, "at rest");
    prop_assert_eq!(s.by_hand.tasks(), 0, "every task ended");
    prop_assert_eq!(s.net.count(s.inbox.id()) + s.net.count(s.out.id()), total);
    prop_assert_eq!(
        s.net.transition_status(s.swap).unwrap().enabling_degree,
        1,
        "the token read is free once its loans are all back"
    );
    Ok(())
}

proptest! {
    #![proptest_config(config(48))]

    #[test]
    fn async_firings_account_for_every_token_and_stop_cleanly(
        tokens in 1u32..6,
        auto_concurrency in 1u32..4,
        tries in 1u32..3,
        ops in prop::collection::vec(op(), 0..60),
    ) {
        run(tokens, auto_concurrency, tries, ops)?;
    }
}

/// A loan moved out of its future, then dropped, then a call: the token it
/// read is free at that call, and not before.
#[test]
fn a_loan_moved_out_frees_its_token_at_the_net_s_next_call() {
    let mut s = shop(1, 1, 1);
    s.net.fire(None).unwrap();
    s.by_hand.run_until_stalled();
    s.hub.decide(0, Act::Leak);
    s.by_hand.run_until_stalled();
    s.net.catch_up().unwrap();
    assert_eq!(s.net.count(s.out.id()), 1);
    assert_eq!(
        s.net.transition_status(s.swap).unwrap().enabling_degree,
        0,
        "the loan is out"
    );
    s.hub.drop_leaked();
    assert_eq!(
        s.net.transition_status(s.swap).unwrap().enabling_degree,
        0,
        "not before a call"
    );
    s.net.catch_up().unwrap();
    assert_eq!(
        s.net.transition_status(s.swap).unwrap().enabling_degree,
        1,
        "back, and found back"
    );
}
