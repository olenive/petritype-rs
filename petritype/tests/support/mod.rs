//! What the tests share: one firing launched and waited for, its failure
//! the error, built on `fire` and `wait`; events with their launch times
//! masked, to compare whole; a gate that holds a transition function, with
//! the returns of functions heard ([`gate`]); and two small executors for
//! async functions ([`executors`]); a till a firing holds, something due in
//! it ([`held`]); and an observer that knows only what it is told
//! ([`notebook`]); and the delivery van that declares completion criteria
//! ([`van`]), and the harbour whose ship's hold a read arc reads whole
//! ([`harbour`]).

#![allow(dead_code, reason = "each test binary uses the helpers it needs")]

pub mod executors;
pub mod gate;
pub mod harbour;
pub mod held;
pub mod notebook;
pub mod van;

use std::time::SystemTime;

use petritype::{Event, Firing, Launch, Net, NetError, Outcome, TransitionId};

/// The time a launch reads as once [`timeless`] has masked it.
pub const UNTIMED: SystemTime = SystemTime::UNIX_EPOCH;

/// `events` with the time of every launch, at any depth, masked as
/// [`UNTIMED`]: for a test that compares whole events, since the time is the
/// wall clock's. The tests of that time read it as it is.
pub fn timeless(events: impl IntoIterator<Item = Event>) -> Vec<Event> {
    events.into_iter().map(untimed).collect()
}

fn untimed(event: Event) -> Event {
    match event {
        Event::Reserved {
            firing,
            transition,
            tokens,
            due_at,
            room_reserved,
            left_behind,
            times,
            amounts,
            ..
        } => Event::Reserved {
            firing,
            transition,
            reserved_at: UNTIMED,
            tokens,
            due_at,
            room_reserved,
            left_behind,
            times,
            amounts,
        },
        Event::Launched {
            firing,
            transition,
            tokens,
            launch_value,
            due_at,
            deadline_at,
            room_reserved,
            left_behind,
            times,
            amounts,
            ..
        } => Event::Launched {
            firing,
            transition,
            launched_at: UNTIMED,
            tokens,
            launch_value,
            due_at,
            deadline_at,
            room_reserved,
            left_behind,
            times,
            amounts,
        },
        Event::Nested {
            place,
            token,
            net,
            nested_id,
            event,
        } => Event::Nested {
            place,
            token,
            net,
            nested_id,
            event: Box::new(untimed(*event)),
        },
        Event::Subnet {
            place,
            nested_id,
            event,
        } => Event::Subnet {
            place,
            nested_id,
            event: Box::new(untimed(*event)),
        },
        other => other,
    }
}

/// One firing launched and waited for, its failure the error.
pub trait Waiting {
    /// Fires `transition` and waits for it to land, its failure the error.
    fn fire_and_wait(&mut self, transition: TransitionId) -> Result<(), NetError>;

    /// Fires the net's choice, here or in a net inside it, and waits for
    /// it, its failure the error. `None` when nothing could fire.
    fn fire_choice_and_wait(&mut self) -> Result<Option<Firing>, NetError>;

    /// The transition [`fire_choice_and_wait`](Waiting::fire_choice_and_wait)
    /// fired.
    fn step_one(&mut self) -> Result<Option<TransitionId>, NetError> {
        Ok(self
            .fire_choice_and_wait()?
            .map(|firing| firing.transition()))
    }
}

impl Waiting for Net {
    fn fire_and_wait(&mut self, transition: TransitionId) -> Result<(), NetError> {
        let firing = self
            .fire_with(transition, Launch::WAIT)?
            .expect("a named fire launches or is refused");
        ended(&firing)
    }

    fn fire_choice_and_wait(&mut self) -> Result<Option<Firing>, NetError> {
        let Some(firing) = self.fire_with(None, Launch::WAIT)? else {
            return Ok(None);
        };
        ended(&firing)?;
        Ok(Some(firing))
    }
}

/// `Ok` for a firing that landed, its failure for one that failed.
///
/// # Panics
///
/// For a firing that has not ended.
pub fn ended(firing: &Firing) -> Result<(), NetError> {
    match firing.outcome() {
        Some(Outcome::Failed(failed)) => Err(NetError::FiringFailed(failed.clone())),
        Some(_) => Ok(()),
        None => panic!("{firing:?} has not ended"),
    }
}
