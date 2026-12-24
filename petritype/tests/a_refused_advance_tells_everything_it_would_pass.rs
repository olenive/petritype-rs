//! An advance of a clock that stands still, refused for what is due, tells
//! everything it would pass: the earliest leads, and `also` holds the
//! others, by instant, and of one instant in the order the tree is walked
//! and, within a net, its timed transitions, rechecks, deadlines, then
//! tries by firing. What is due at the instant asked, or later, is not
//! passed and not told.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, SystemTime};

use petritype::{
    Clock, DueFirst, ExternalState, Guard, Lent, Net, NetBuilder, NetError, TakeArc, Timing,
    TransitionBuilder, TransitionId,
};

/// 2027-01-15T09:00:00Z.
fn nine() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_799_971_200 + 9 * 3_600)
}

fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

/// A builder whose clock stands still at nine.
fn still() -> NetBuilder {
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(nine()));
    b.exposed();
    b
}

/// `name`, inline, which takes from a place of its own, seeded with one
/// token, and fails its first try.
fn with_token<'b>(b: &'b mut NetBuilder, name: &str) -> TransitionBuilder<'b> {
    let place = b.place::<u32>(format!("{name} in"));
    b.seed(place, [1]);
    let tried = AtomicBool::new(false);
    let mut transition = b.transition(
        name,
        (TakeArc::new(place).named("in"),),
        (),
        move |_: Lent<u32>| match tried.swap(true, Ordering::SeqCst) {
            true => Ok(()),
            false => Err(std::io::Error::other("not yet")),
        },
    );
    transition.inline();
    transition
}

/// `name`, due to fire `after` seconds on.
fn timed(b: &mut NetBuilder, name: &str, after: u64) {
    with_token(b, name).timing(Timing::after(secs(after)));
}

/// `name`, whose guard is false and asked again every `every` seconds.
fn looking(b: &mut NetBuilder, name: &str, every: u64) {
    with_token(b, name)
        .guard(Guard::function("dark", ("in",), |_: &u32| false))
        .reads_external_state(ExternalState::new().recheck_every(secs(every)));
}

/// A net that holds each kind of thing due ten seconds on, declared in the
/// order opposite to the one they are told in, one of its own five seconds
/// on, and a subnet, `Bay`, with one three seconds on and one ten.
fn bakery() -> Net {
    let mut inner = NetBuilder::new();
    timed(&mut inner, "Chime", 10);
    timed(&mut inner, "Ring", 3);
    let mut b = still();
    b.subnet_place("Bay", inner.build().unwrap());
    with_token(&mut b, "Charge")
        .tries(2)
        .wait_between_tries(Timing::after(secs(10)));
    with_token(&mut b, "Glaze")
        .tries(2)
        .wait_between_tries(Timing::after(secs(60)))
        .net_time_deadline(Timing::after(secs(10)));
    looking(&mut b, "Look", 10);
    timed(&mut b, "Tick", 10);
    timed(&mut b, "Bake", 5);
    let mut net = b.build().unwrap();
    for name in ["Charge", "Glaze"] {
        let transition = net.transition_named(name).unwrap();
        let firing = net.fire(transition).unwrap().expect("named");
        assert!(firing.is_between_tries());
    }
    // Asks what reads external state, which fires nothing.
    assert!(net.fire(None).unwrap().is_none());
    net
}

/// The name of `net`'s transition `id`.
fn name_in(net: &Net, id: TransitionId) -> String {
    let (_, info) = net.transitions().find(|(each, _)| *each == id).unwrap();
    info.name.to_string()
}

/// The refusal `answer` is.
fn refused(answer: Result<SystemTime, NetError>) -> DueFirst {
    match answer {
        Err(NetError::DueFirst(due)) => due,
        other => panic!("due first, not {other:?}"),
    }
}

/// Each thing `refusal` tells, its transition by name and the seconds after
/// nine it is due, the one that leads first.
fn told(net: &Net, refusal: &DueFirst) -> Vec<(String, u64)> {
    let bay = net.subnet(net.place_named("Bay").unwrap()).unwrap();
    std::iter::once(refusal)
        .chain(&*refusal.also)
        .map(|each| {
            let of = if each.net == net.id() { net } else { bay };
            assert_eq!(each.net, of.id());
            (
                name_in(of, each.transition),
                each.due.duration_since(nine()).unwrap().as_secs(),
            )
        })
        .collect()
}

fn named(expected: &[(&str, u64)]) -> Vec<(String, u64)> {
    expected
        .iter()
        .map(|&(name, at)| (name.to_owned(), at))
        .collect()
}

/// Everything due before the instant asked is told, in one order, each once.
#[test]
fn everything_an_advance_would_pass_is_told_in_order() {
    let mut net = bakery();
    let refusal = refused(net.advance_by(secs(30)));
    assert_eq!(
        told(&net, &refusal),
        named(&[
            ("Ring", 3),
            ("Bake", 5),
            ("Tick", 10),
            ("Look", 10),
            ("Glaze", 10),
            ("Charge", 10),
            ("Chime", 10),
        ])
    );
    assert!(refusal.also.iter().all(|each| each.also.is_empty()));
    assert_eq!(net.now(), nine(), "nothing changed");
    assert_eq!(refused(net.advance_to(nine() + secs(30))), refusal);
}

/// What is due at the instant asked is not passed, and not told; one
/// nanosecond on, it is.
#[test]
fn what_is_due_at_the_instant_asked_is_not_told() {
    let mut net = bakery();
    let refusal = refused(net.advance_by(secs(10)));
    assert_eq!(told(&net, &refusal), named(&[("Ring", 3), ("Bake", 5)]));
    let refusal = refused(net.advance_by(secs(10) + Duration::from_nanos(1)));
    assert_eq!(refusal.also.len(), 6, "{refusal}");
    let refusal = refused(net.advance_by(secs(5)));
    assert_eq!(told(&net, &refusal), named(&[("Ring", 3)]));
    assert!(refusal.also.is_empty());
}

/// An advance that names no instant is refused for what is due by the
/// clock's reading, and tells that alone; one that names an instant tells
/// what it would pass beside it.
#[test]
fn an_advance_to_the_next_thing_due_tells_what_is_due_by_the_reading() {
    let mut b = still();
    for (name, after) in [("Later", 20), ("Second", 10), ("First", 10)] {
        timed(&mut b, name, after);
    }
    let mut net = b.build().unwrap();
    assert_eq!(net.advance().unwrap(), nine() + secs(10));
    let names = |net: &Net, refusal: &DueFirst| -> Vec<String> {
        std::iter::once(refusal)
            .chain(&*refusal.also)
            .map(|each| name_in(net, each.transition))
            .collect()
    };
    let refusal = refused(net.advance());
    assert_eq!(names(&net, &refusal), ["Second", "First"]);
    let refusal = refused(net.advance_by(secs(11)));
    assert_eq!(names(&net, &refusal), ["Second", "First", "Later"]);
    assert_eq!(
        refusal.to_string(),
        "the clock stands still, and transition \"Second\" is due to fire at \
         2027-01-15T09:00:10.000Z, the clock's reading, and has not been chosen: that happens \
         when its net next chooses, once nothing holds it up; also, transition \"First\" is due \
         to fire at 2027-01-15T09:00:10.000Z, the clock's reading, and has not been chosen: that \
         happens when its net next chooses, once nothing holds it up; also, transition \"Later\" \
         is due to fire at 2027-01-15T09:00:20.000Z, before the instant asked: it happens when \
         its net next chooses"
    );
}

/// The message says the first three and how many more there are, and where
/// each is. The way there is advised of the first alone: an advance to the
/// instant of another would be refused for it.
#[test]
fn the_message_says_three_and_how_many_more() {
    let mut net = bakery();
    let bay = net.subnet(net.place_named("Bay").unwrap()).unwrap().id();
    let refusal = refused(net.advance_by(secs(30)));
    let said = refusal.to_string();
    let ring = format!("transition \"Ring\" in net \"{bay:?}\"");
    assert!(
        said.starts_with(&format!("the clock stands still, and {ring}")),
        "{said}"
    );
    assert!(
        said.ends_with(
            "before the instant asked: advance to that first, and it happens when its net next \
             chooses; also, transition \"Bake\" is due to fire at 2027-01-15T09:00:05.000Z, \
             before the instant asked: it happens when its net next chooses; also, transition \
             \"Tick\" is due to fire at 2027-01-15T09:00:10.000Z, before the instant asked: it \
             happens when its net next chooses, and 4 more"
        ),
        "{said}"
    );
}

/// Each kind of thing due, where it follows another, says what it is and
/// what ends it.
#[test]
fn each_kind_says_what_it_is_where_it_follows_another() {
    type Declare = fn(&mut NetBuilder);
    let cases: [(Declare, bool, &str); 3] = [
        (
            |b| looking(b, "Look", 10),
            false,
            "transition \"Look\" is due to be asked again at 2027-01-15T09:00:10.000Z, before \
             the instant asked: it happens when its net next chooses or is read",
        ),
        (
            |b| {
                with_token(b, "Glaze")
                    .tries(2)
                    .wait_between_tries(Timing::after(secs(60)))
                    .net_time_deadline(Timing::after(secs(10)));
            },
            true,
            "firing 1 of transition \"Glaze\" reaches its net_time_deadline at \
             2027-01-15T09:00:10.000Z, before the instant asked: it ends when its net next lands \
             or fails it",
        ),
        (
            |b| {
                with_token(b, "Glaze")
                    .tries(2)
                    .wait_between_tries(Timing::after(secs(10)));
            },
            true,
            "the next try of firing 1 of transition \"Glaze\" is due at \
             2027-01-15T09:00:10.000Z, before the instant asked: it happens when its net next \
             lands and fails firings",
        ),
    ];
    for (declare, fires, words) in cases {
        let mut b = still();
        timed(&mut b, "Bake", 5);
        declare(&mut b);
        let mut net = b.build().unwrap();
        if fires {
            let glaze = net.transition_named("Glaze").unwrap();
            net.fire(glaze).unwrap().expect("named");
        }
        assert!(net.fire(None).unwrap().is_none());
        let refusal = refused(net.advance_by(secs(11)));
        assert_eq!(refusal.also.len(), 1, "{refusal}");
        let said = refusal.to_string();
        assert!(said.ends_with(&format!("; also, {words}")), "{said}");
    }
}

/// Telling everything asks no designer's function again: a timed
/// transition's guard and timing are called as often by an advance refused
/// for it as by one that goes to it.
#[test]
fn a_refused_advance_asks_nothing_twice() {
    let calls = |advance: &dyn Fn(&mut Net)| {
        let asked = Arc::new(AtomicUsize::new(0));
        let mut b = still();
        for name in ["Rest", "Rise"] {
            let (guarded, timed) = (asked.clone(), asked.clone());
            with_token(&mut b, name)
                .guard(Guard::function(
                    format!("warm {name}"),
                    ("in",),
                    move |_: &u32| {
                        guarded.fetch_add(1, Ordering::SeqCst);
                        true
                    },
                ))
                .reads_external_state(ExternalState::new().recheck_every(secs(60)))
                .timing(Timing::function(
                    format!("risen {name}"),
                    (),
                    move |start: SystemTime| {
                        timed.fetch_add(1, Ordering::SeqCst);
                        start.checked_add(secs(10))
                    },
                ));
        }
        let mut net = b.build().unwrap();
        advance(&mut net);
        asked.load(Ordering::SeqCst)
    };
    let gone = calls(&|net| {
        assert_eq!(net.advance().unwrap(), nine() + secs(10));
    });
    let held = calls(&|net| {
        assert_eq!(refused(net.advance_by(secs(11))).also.len(), 1);
    });
    assert!(gone > 0);
    assert_eq!(held, gone);
}
