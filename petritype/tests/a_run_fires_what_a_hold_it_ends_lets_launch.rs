//! A run fires what a hold its round ended lets launch (`rules/firing.md`
//! 4, `rules/nets-inside-nets.md` 21): it ends once nothing it can launch
//! or land remains, so a round that changed nothing but the hold its choice
//! ended is not the run's last where the net the hold let go has something
//! to launch. As in the Python library's record of the same net. A
//! sequential run goes on once where its round left something able to
//! launch, and a concurrent launch phase passes again over a net whose hold
//! lapsed in it; that a run goes on so only once until a round does
//! something is `drivers`' own test of it.

use std::sync::mpsc;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use petritype::drivers::{self, Limits, Mode};
use petritype::{
    Clock, Lent, ManualTime, Net, NetBuilder, PlaceRef, ReadArc, Stepping, TakeArc, Waiting,
};

mod support;
use support::gate::{Gate, PATIENCE, patiently};

/// 2026-12-12T09:00:00Z.
fn nine() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_765_530_000)
}

/// The nets of [`lifting`] and the places a test reads.
struct Lifting {
    outer: Net,
    boxes: PlaceRef<Net>,
    released: PlaceRef<u32>,
    worked: PlaceRef<u32>,
    noted: PlaceRef<u32>,
}

/// The box, on `Boxes` with `stepping`, has `Work` in flight on a thread,
/// which waits at `gate`, and `Note`, enabled. `Ship` takes the box and the
/// order that `Check`, reserved, reads; it waits for both, and a choice
/// holds the box still. `Release`, inline, opens the gate and waits until
/// `Work`'s function has returned, so that `Work` lands after the choice of
/// the round that launched `Release`. The clock stands still, or moves on a
/// source of real time no one moves.
fn lifting(gate: &Gate, moving: bool, stepping: Stepping) -> Lifting {
    let mut inner = NetBuilder::new();
    inner.exposed();
    let jobs = inner.place::<u32>("Jobs");
    let worked = inner.place::<u32>("Worked");
    let notes = inner.place::<u32>("Notes");
    let noted = inner.place::<u32>("Noted");
    inner.seed(jobs, [1]);
    let held = gate.clone();
    let work = inner
        .transition(
            "Work",
            (TakeArc::new(jobs).named("job"),),
            (worked.named("worked").passing_on("job"),),
            move |job: Lent<u32>| {
                held.pass();
                (job.pass_on(),)
            },
        )
        .real_time_limit(Duration::from_secs(600))
        .id();
    inner
        .transition(
            "Note",
            (TakeArc::new(notes).named("note"),),
            (noted.named("noted").passing_on("note"),),
            |note: Lent<u32>| (note.pass_on(),),
        )
        .inline();
    let inner = inner.build().unwrap();

    let (returned, heard) = mpsc::channel::<()>();
    let heard = Arc::new(Mutex::new(heard));
    let mut b = NetBuilder::new();
    b.exposed();
    let clock = Clock::simulated(nine());
    b.clock(if moving {
        clock.rate(1.0).source(ManualTime::new(nine()))
    } else {
        clock
    });
    let orders = b.place::<u32>("Orders");
    let boxes = b.place_nested::<Net>("Boxes");
    let shipped = b.place::<u32>("Shipped");
    let releases = b.place::<u32>("Releases");
    let released = b.place::<u32>("Released");
    b.seed(orders, [7]);
    b.seed(boxes, [inner]);
    b.stepping(boxes, stepping);
    let check = b
        .transition(
            "Check",
            (ReadArc::new(orders).named("order"),),
            (),
            |_: &u32| {},
        )
        .inline()
        .waits_for_launch()
        .priority(2.0)
        .id();
    b.transition(
        "Ship",
        (
            TakeArc::new(boxes).named("box"),
            TakeArc::new(orders).named("order"),
        ),
        (shipped.named("shipped").passing_on("order"),),
        |_: Lent<Net>, order: Lent<u32>| (order.pass_on(),),
    )
    .inline();
    let opens = gate.clone();
    b.transition(
        "Release",
        (TakeArc::new(releases).named("token"),),
        (released.named("released").passing_on("token"),),
        move |token: Lent<u32>| {
            opens.open();
            heard
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .recv_timeout(PATIENCE)
                .expect("Work's function returns");
            (token.pass_on(),)
        },
    )
    .inline();
    let mut outer = b.build().unwrap();

    assert!(outer.fire(check).unwrap().expect("named").is_reserved());
    let token = outer.tokens(boxes.id()).next().unwrap().0;
    let working = outer
        .nested_scope(boxes.id(), token, |nets| nets[0].1.fire(work))
        .unwrap()
        .unwrap()
        .expect("named");
    assert!(!working.is_reserved());
    gate.arrivals(1);
    // Work's return is told as its result is with the net.
    outer.wake_on_return(move || {
        let _ = returned.send(());
    });
    assert!(
        outer.fire(None).unwrap().is_none(),
        "the choice holds the box"
    );
    outer
        .nested_scope(boxes.id(), token, |nets| nets[0].1.put(notes, 1))
        .unwrap();
    outer.put(releases, 1);
    Lifting {
        outer,
        boxes,
        released,
        worked,
        noted,
    }
}

/// The values of `place` of `net`.
fn values(net: &Net, place: PlaceRef<u32>) -> Vec<u32> {
    net.tokens(place.id())
        .map(|(_, value)| *value.downcast_ref::<u32>().expect("a u32"))
        .collect()
}

/// The values of `place` in the box.
fn in_the_box(net: &Net, boxes: PlaceRef<Net>, place: PlaceRef<u32>) -> Vec<u32> {
    let token = net.tokens(boxes.id()).next().expect("the box").0;
    values(net.nested(boxes.id(), token).unwrap()[0].1, place)
}

/// The round that launches `Release` lands `Work` after its choice, the box
/// still held; the next round changes nothing but the hold, which its
/// choice ends, `Ship` waiting only for the reservation then. A round more
/// fires `Note`, so the run goes on and fires it, and then waits for
/// `Check`'s launch. A concurrent run launches nothing of the net around
/// while a net of an inner-first place has something in flight, so it
/// never launches `Release` there: the box takes turns for it.
#[test]
fn a_run_fires_in_a_net_whose_hold_its_round_ended_though_the_round_changed_nothing_else() {
    for stepping in [Stepping::InnerFirst, Stepping::TakeTurns] {
        for mode in [Mode::Sequential, Mode::Concurrent] {
            if (stepping, mode) == (Stepping::InnerFirst, Mode::Concurrent) {
                continue;
            }
            for moving in [false, true] {
                let case = format!("{stepping:?}, {mode:?}, the clock moving: {moving}");
                let gate = Gate::new();
                let Lifting {
                    mut outer,
                    boxes,
                    released,
                    worked,
                    noted,
                } = lifting(&gate, moving, stepping);
                let summary = patiently("the run", &mut outer, move |net| {
                    drivers::run(net, mode, Limits::default())
                });
                let summary = summary.unwrap_or_else(|error| panic!("{case}: {error}"));
                assert_eq!(in_the_box(&outer, boxes, worked), [1], "{case}");
                assert_eq!(values(&outer, released), [1], "{case}");
                assert_eq!(
                    in_the_box(&outer, boxes, noted),
                    [1],
                    "{case}: the run ended before the launch its last round's choice let"
                );
                assert!(!summary.quiesced, "{case}");
                assert!(
                    matches!(&summary.waiting, Some(Waiting::Launch(launch)) if launch.name == "Check"),
                    "{case}: {:?}",
                    summary.waiting
                );
                let token = outer.tokens(boxes.id()).next().unwrap().0;
                let inner = outer.nested(boxes.id(), token).unwrap()[0].1.id();
                assert!(outer.net_held_by(inner).is_empty(), "{case}");
            }
        }
    }
}
