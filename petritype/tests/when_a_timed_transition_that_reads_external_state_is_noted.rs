//! When a timed transition that reads external state has its start noted
//! (`rules/time.md` 11, `rules/nets-and-tokens.md` 14), recorded with what is
//! asked then, as in the Python library, whose engine gives each row the
//! same.
//!
//! - A change that reaches it notes it at the event, its guard and its
//!   timing asked then: a token put in the place it takes from, or the
//!   firing of another transition that puts one there.
//! - Where only the external state turned, nothing tells the net: it is
//!   noted by the next choice or reading that asks it. A listing and what
//!   the net waits for do; so does a fire by name of another transition
//!   where its own priority could be above that one's. A fire by name and
//!   the status of a transition that it could not outrank leave it, and so
//!   do a put elsewhere and a catch-up.
//! - What is next due, and so an advance to it, reads what is noted, and
//!   begins no piece of work of its own (`rules/nets-and-tokens.md` 14): it
//!   notes the transition only where a choice or a reading since it was
//!   last asked has begun one and left it.
//!
//! `Send` takes from `Mail`, its guard asking whether an office outside the
//! net is open, and is due ten seconds after its start; `Post` takes from
//! `Other`; `Tick` is due at 4 s. The office opens at 1 s on a clock that
//! stands still, an act follows, and the listing at 2 s, or as the act left
//! the clock, tells the start noted.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use petritype::{
    Clock, ExternalState, Guard, Lent, Net, NetBuilder, PlaceRef, Priority, TakeArc, Timing,
    TransitionId,
};

fn start() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_799_971_200 + 9 * 3_600)
}

fn at(seconds: u64) -> SystemTime {
    start() + Duration::from_secs(seconds)
}

/// The calls of `Send`'s guard and timing, in order.
#[derive(Clone, Default)]
struct Asked(Arc<Mutex<Vec<String>>>);

impl Asked {
    fn note(&self, call: String) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(call);
    }

    fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

/// The net, its functions' calls and the office.
struct Posting {
    net: Net,
    asked: Asked,
    open: Arc<AtomicBool>,
    mail: PlaceRef<u32>,
    out: PlaceRef<u32>,
    send: TransitionId,
    post: TransitionId,
}

/// The net with `Mail` holding a letter and `Post` putting its token
/// `Elsewhere`; where `reaches`, `Mail` empty and `Post` putting it there.
/// `Send`'s priority is a function's 5 where `high`, else none is declared.
fn posting(high: bool, reaches: bool) -> Posting {
    let asked = Asked::default();
    let open = Arc::new(AtomicBool::new(false));
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(start()));
    b.exposed();
    let mail = b.place::<u32>("Mail");
    let other = b.place::<u32>("Other");
    let out = b.place::<u32>("Out");
    let sent = b.place::<u32>("Sent");
    let elsewhere = b.place::<u32>("Elsewhere");
    if !reaches {
        b.seed(mail, [1]);
    }
    b.seed(other, [1]);
    let (noted, is_open) = (asked.clone(), Arc::clone(&open));
    let timed = asked.clone();
    let mut send = b.transition(
        "Send",
        (TakeArc::new(mail).named("m"),),
        (sent.named("sent"),),
        |m: Lent<u32>| (*m,),
    );
    send.inline()
        .reads_external_state(ExternalState::new())
        .guard(Guard::function("is_open", ("m",), move |m: &u32| {
            noted.note(format!("guard({m})"));
            is_open.load(Ordering::SeqCst)
        }))
        .timing(Timing::function("ten", (), move |from: SystemTime| {
            let after = from.duration_since(start()).unwrap_or_default().as_secs();
            timed.note(format!("timing(+{after}s)"));
            from.checked_add(Duration::from_secs(10))
        }));
    if high {
        send.priority(Priority::function("high", ("m",), |_: &u32| 5.0));
    }
    let send = send.id();
    let to = if reaches { mail } else { elsewhere };
    let post = b
        .transition(
            "Post",
            (TakeArc::new(other).named("o"),),
            (to.named("posted"),),
            |o: Lent<u32>| (*o,),
        )
        .inline()
        .id();
    b.transition("Tick", (), (out.named("tick"),), || (1_u32,))
        .inline()
        .timing(Timing::after(Duration::from_secs(4)));
    let mut net = b.build().expect("the net builds");
    net.check_kept_answers(false);
    asked.take();
    Posting {
        net,
        asked,
        open,
        mail,
        out,
        send,
        post,
    }
}

/// Something a program does on the net.
type Act = fn(&mut Posting);

const NOTHING: Act = |_| {};
const PUT_IN_MAIL: Act = |p| {
    p.net.put(p.mail, 3);
};
const PUT_ELSEWHERE: Act = |p| {
    p.net.put(p.out, 3);
};
const NEXT_DUE: Act = |p| {
    assert!(p.net.next_due().is_some());
};
const CATCH_UP: Act = |p| {
    p.net.catch_up().unwrap();
};
/// To the next thing due.
const ADVANCE: Act = |p| {
    p.net.advance().expect("something is due");
};
const ADVANCE_TO: Act = |p| {
    let to = at(1) + Duration::from_millis(500);
    p.net.advance_to(to).expect("nothing is due before");
};
const FIRE_POST: Act = |p| {
    p.net.fire(p.post).expect("Post fires");
};
const STATUS_OF_POST: Act = |p| {
    p.net.transition_status(p.post).expect("a transition");
};
const LISTING: Act = |p| {
    p.net.transition_statuses();
};
const WAITING: Act = |p| {
    p.net.waiting();
};

/// What each of `acts` asks, the office opened at 1 s, and the start noted,
/// in seconds, with what the listing that tells it asks.
fn noted(mut p: Posting, acts: &[Act]) -> (Vec<String>, String, u64) {
    p.net.advance_to(at(1)).expect("nothing is due before");
    p.open.store(true, Ordering::SeqCst);
    p.asked.take();
    let asked = acts
        .iter()
        .map(|act| {
            act(&mut p);
            p.asked.take().join(" ")
        })
        .collect();
    if p.net.now() < at(2) {
        p.net.advance_to(at(2)).expect("nothing is due before");
        p.asked.take();
    }
    let told = p.net.transition_statuses()[p.send.index() as usize].clone();
    let since = told.enabled_since.expect("Send is enabled");
    let since = since.duration_since(start()).expect("after the start");
    (asked, p.asked.take().join(" "), since.as_secs())
}

/// Asked and noted at 1 s, by the act.
const AT_ONE: &str = "guard(1) timing(+1s)";

#[test]
fn a_change_that_reaches_it_notes_it_at_the_event() {
    let (asked, listing, since) = noted(posting(false, false), &[PUT_IN_MAIL]);
    assert_eq!(asked, [AT_ONE], "at the put, not at the reading");
    assert_eq!((listing.as_str(), since), ("guard(1)", 1));

    let (asked, listing, since) = noted(posting(false, true), &[FIRE_POST]);
    assert_eq!(asked, [AT_ONE], "at Post's landing, which puts the letter");
    assert_eq!((listing.as_str(), since), ("guard(1)", 1));
}

#[test]
fn a_turn_of_the_external_state_alone_is_noted_by_the_next_choice_or_reading() {
    for (name, act) in [("a listing", LISTING), ("what it waits for", WAITING)] {
        let (asked, _, since) = noted(posting(false, false), &[act]);
        assert_eq!((asked, since), (vec![AT_ONE.to_owned()], 1), "{name}");
    }
    for (name, act) in [
        ("nothing", NOTHING),
        ("what is next due", NEXT_DUE),
        ("a catch-up", CATCH_UP),
        ("an advance to an instant", ADVANCE_TO),
        ("a put elsewhere", PUT_ELSEWHERE),
    ] {
        let (asked, listing, since) = noted(posting(false, false), &[act]);
        assert_eq!(asked, [""], "{name}");
        assert_eq!(
            (listing.as_str(), since),
            ("guard(1) timing(+2s)", 2),
            "{name}"
        );
    }
    let (asked, listing, since) = noted(posting(false, false), &[ADVANCE]);
    assert_eq!(asked, [""], "an advance to what is next due");
    assert_eq!((listing.as_str(), since), ("guard(1) timing(+4s)", 4));
}

/// Where `Send`'s priority could be above `Post`'s, the fire asks it, and
/// so notes it; else neither the fire nor the status of `Post` asks it.
#[test]
fn a_fire_by_name_of_another_notes_it_only_where_it_could_outrank_that_one() {
    let (asked, _, since) = noted(posting(true, false), &[FIRE_POST]);
    assert_eq!((asked, since), (vec![AT_ONE.to_owned()], 1));
    for act in [FIRE_POST, STATUS_OF_POST] {
        let mut p = posting(false, false);
        p.net.advance_to(at(1)).expect("nothing is due before");
        p.open.store(true, Ordering::SeqCst);
        act(&mut p);
        PUT_ELSEWHERE(&mut p);
        CATCH_UP(&mut p);
        assert_eq!(p.asked.take(), Vec::<String>::new());
    }
}

/// The fire, or the status of `Post`, began a piece of work and left `Send`
/// to be asked in it: what is next due, which an advance reads too, then
/// asks and notes it.
#[test]
fn what_is_next_due_notes_it_where_a_piece_of_work_since_left_it() {
    for before in [FIRE_POST, STATUS_OF_POST] {
        for act in [NEXT_DUE, ADVANCE, ADVANCE_TO] {
            let (asked, _, since) = noted(posting(false, false), &[before, act]);
            assert_eq!((asked, since), (vec![String::new(), AT_ONE.to_owned()], 1));
        }
    }
}
