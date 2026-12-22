//! What the status of one transition asks of a net's designer's functions,
//! recorded call by call ([`Net::transition_status`]), as in the Python
//! library's record of the same net.
//!
//! A net carries parcels: `Load` takes one from `Dock` to `Belt`, `Scan`
//! from `Belt` to `Scanned` and `Ship` from `Scanned` to `Shipped`, each
//! with a guard that records its call. Each place holds one parcel, so each
//! transition is enabled. The status of one transition asks its own
//! functions once. Whether it is firable, and what outranks it, turn on the
//! rest of the net, so it asks of the other transitions only those whose
//! priority could be above its own, and of those that declare a number
//! only until the highest firable one is known. An answer the net keeps
//! costs nothing: only a transition that reads external state is asked
//! again in a new piece of work.
//!
//! [`ASKED`] holds what each act asks, by situation; `|` marks where the
//! program's next call begins. Nothing fires and nothing waits.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime};

use petritype::{
    Clock, ExternalState, Guard, Lent, Net, NetBuilder, Priority, TakeArc, Timing, TransitionId,
};

/// The calls of the net's functions, each written `name(argument)`, in
/// order, and `|` where the program's next call begins.
#[derive(Clone, Default)]
struct Asked(Arc<Mutex<Vec<String>>>);

impl Asked {
    fn record(&self, function: &str, argument: impl std::fmt::Display) {
        self.calls().push(format!("{function}({argument})"));
    }

    fn next_call(&self) {
        self.calls().push("|".to_owned());
    }

    /// The calls recorded since the last take, written in one line.
    fn take(&self) -> String {
        std::mem::take(&mut *self.calls()).join(" ")
    }

    fn calls(&self) -> MutexGuard<'_, Vec<String>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The net of `situation`, its clock standing still:
///
/// - `no_priority`: no transition declares a priority.
/// - `scan_higher`: `Scan`'s priority is a function, which answers 5.
/// - `scan_external`: `Scan` reads external state, and no transition
///   declares a priority.
/// - `scan_external_higher`: `Scan` reads external state and its priority
///   is a function, which answers 5.
/// - `declared`: `Scan` declares priority 5 and `Ship` 3.
/// - `declared_scan_refuses`: so, and `Scan`'s guard says no.
/// - `declared_scan_fails_later`: so, `Belt` holds a second parcel, 4, and
///   `Scan` may fire twice at once, its guard panicking for parcel 4, which
///   only its enabling degree asks of.
/// - `ship_timed_external`: `Ship` declares a timing and reads external
///   state, and no transition declares a priority.
/// - [`BOTH_TIMED`]: `Scan` declares a timing and its priority is a
///   function, which answers 5, and `Ship` is as in `ship_timed_external`.
///
/// It does not check what it keeps: the check asks the functions too.
fn parcels(situation: &str, asked: &Asked) -> Net {
    let start = SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000);
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(start));
    let dock = b.place::<u32>("Dock");
    let belt = b.place::<u32>("Belt");
    let scanned = b.place::<u32>("Scanned");
    let shipped = b.place::<u32>("Shipped");
    b.seed(dock, [1]);
    let fails_later = situation == "declared_scan_fails_later";
    b.seed(belt, if fails_later { vec![2, 4] } else { vec![2] });
    b.seed(scanned, [3]);
    let guard = |name: &'static str, says: bool| {
        let asked = asked.clone();
        Guard::function(name, ("parcel",), move |parcel: &u32| {
            asked.record(name, parcel);
            assert!(*parcel != 4, "Scan's guard fails");
            says
        })
    };
    let timing = |name: &'static str| {
        let asked = asked.clone();
        Timing::function(name, (), move |at: SystemTime| {
            let after = at.duration_since(start).unwrap_or_default().as_secs();
            asked.record(name, format!("+{after}s"));
            at.checked_add(Duration::from_secs(10))
        })
    };
    let pass = |parcel: Lent<u32>| (parcel.pass_on(),);
    let on = |place: petritype::PlaceRef<u32>| place.named("on").passing_on("parcel");
    b.transition(
        "Load",
        (TakeArc::new(dock).named("parcel"),),
        (on(belt),),
        pass,
    )
    .guard(guard("load_guard", true))
    .inline();
    let mut scan = b.transition(
        "Scan",
        (TakeArc::new(belt).named("parcel"),),
        (on(scanned),),
        pass,
    );
    scan.guard(guard("scan_guard", situation != "declared_scan_refuses"))
        .inline();
    if situation.starts_with("scan_external") {
        scan.reads_external_state(ExternalState::new());
    }
    if situation.contains("_higher") {
        let asked = asked.clone();
        scan.priority(Priority::function(
            "scan_priority",
            ("parcel",),
            move |parcel: &u32| {
                asked.record("scan_priority", parcel);
                5.0
            },
        ));
    }
    if situation.starts_with("declared") {
        scan.priority(5.0);
    }
    if fails_later {
        scan.auto_concurrency(2);
    }
    if situation.starts_with("scan_timed") {
        scan.timing(timing("scan_timing"));
    }
    let mut ship = b.transition(
        "Ship",
        (TakeArc::new(scanned).named("parcel"),),
        (on(shipped),),
        pass,
    );
    ship.guard(guard("ship_guard", true)).inline();
    if situation.starts_with("declared") {
        ship.priority(3.0);
    }
    if situation.ends_with("ship_timed_external") {
        ship.timing(timing("ship_timing"))
            .reads_external_state(ExternalState::new());
    }
    let mut net = b.build().expect("the parcels net builds");
    net.check_kept_answers(false);
    net
}

/// `name`'s id in `net`.
fn named(net: &Net, name: &str) -> TransitionId {
    net.transition_named(name).expect("a transition of the net")
}

/// The acts, in the order of each row of [`ASKED`]: the status of one
/// transition, of `Load` twice, and the listing.
const ACTS: [&str; 5] = ["Load", "Load, Load", "Scan", "Ship", "listing"];

/// What `act` asks in `situation`, on a net of its own built for it,
/// nothing asked yet.
fn asked_by(act: &str, situation: &str) -> String {
    let asked = Asked::default();
    let net = parcels(situation, &asked);
    asked.take();
    if act == "listing" {
        let _ = net.transition_statuses();
    } else {
        for (position, name) in act.split(", ").enumerate() {
            if position > 0 {
                asked.next_call();
            }
            let _ = net.transition_status(named(&net, name));
        }
    }
    asked.take()
}

/// What each act of [`ACTS`] asks, by situation, and why it asks what it
/// does of the transitions not asked about.
#[rustfmt::skip]
const ASKED: [(&str, [&str; 5], &str); 8] = [
    ("no_priority",
     ["load_guard(1)", "load_guard(1) |", "scan_guard(2)", "ship_guard(3)",
      "load_guard(1) scan_guard(2) ship_guard(3)"],
     "every priority is 0, so none is above another and only the transition asked about is asked"),
    ("scan_higher",
     ["load_guard(1) scan_guard(2) scan_priority(2)", "load_guard(1) scan_guard(2) scan_priority(2) |",
      "scan_guard(2) scan_priority(2)", "ship_guard(3) scan_guard(2) scan_priority(2)",
      "load_guard(1) scan_guard(2) scan_priority(2) ship_guard(3)"],
     "Scan's priority function may answer above 0, so the status of Load or Ship asks Scan's guard and \
      priority; Ship's priority is 0, never above Load's or Scan's"),
    ("scan_external",
     ["load_guard(1)", "load_guard(1) |", "scan_guard(2)", "ship_guard(3)",
      "load_guard(1) scan_guard(2) ship_guard(3)"],
     "every priority is 0, so Scan, though it reads external state, is asked only about itself"),
    ("scan_external_higher",
     ["load_guard(1) scan_guard(2) scan_priority(2)",
      "load_guard(1) scan_guard(2) scan_priority(2) | scan_guard(2) scan_priority(2)",
      "scan_guard(2) scan_priority(2)", "ship_guard(3) scan_guard(2) scan_priority(2)",
      "load_guard(1) scan_guard(2) scan_priority(2) ship_guard(3)"],
     "as scan_higher; Scan reads external state, so a new piece of work asks it again, while Load's \
      answer is kept"),
    ("declared",
     ["load_guard(1) scan_guard(2)", "load_guard(1) scan_guard(2) |", "scan_guard(2)",
      "ship_guard(3) scan_guard(2)", "load_guard(1) scan_guard(2) ship_guard(3)"],
     "Scan's 5 is above Load's 0, so Load's status asks whether Scan is enabled, which it is, so Ship's \
      3 cannot be the highest and is not asked; nothing is above Scan's 5"),
    ("declared_scan_refuses",
     ["load_guard(1) scan_guard(2) ship_guard(3)", "load_guard(1) scan_guard(2) ship_guard(3) |",
      "scan_guard(2)", "ship_guard(3) scan_guard(2)", "load_guard(1) scan_guard(2) ship_guard(3)"],
     "Scan is not enabled, so Load's status goes on to Ship's 3; Scan's status, not enabled, asks \
      nothing more"),
    ("declared_scan_fails_later",
     ["load_guard(1) scan_guard(2) scan_guard(4) ship_guard(3)",
      "load_guard(1) scan_guard(2) scan_guard(4) ship_guard(3) | scan_guard(4)",
      "scan_guard(2) scan_guard(4)", "ship_guard(3) scan_guard(2) scan_guard(4)",
      "load_guard(1) scan_guard(2) ship_guard(3) scan_guard(4)"],
     "Scan's 5 is above Load's 0 and Ship's 3, so their status asks Scan's enabling degree too, as \
      the listing does, which fails on parcel 4: Scan holds nothing back, so Load's goes on to \
      Ship's 3; the next piece of work asks again only the degree that failed. The listing asks \
      every binding before any degree"),
    ("ship_timed_external",
     ["load_guard(1)", "load_guard(1) |", "scan_guard(2)", "ship_guard(3)",
      "load_guard(1) scan_guard(2) ship_guard(3)"],
     "every priority is 0; the listing asks Ship's guard in its turn, noting its timing, while the \
      status of Load or Scan leaves Ship alone"),
];

#[test]
fn an_act_asks_what_is_recorded() {
    let mut wrong = Vec::new();
    for (situation, acts, why) in ASKED {
        for (act, expected) in ACTS.into_iter().zip(acts) {
            let made = asked_by(act, situation);
            if made != expected {
                wrong.push(format!(
                    "{situation}, {act}: {made:?}, not {expected:?} ({why})"
                ));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} acts:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// Once by its status, however often it is asked within one piece of work
/// or the next, and once by the listing.
#[test]
fn load_s_guard_is_asked_once() {
    for (situation, ..) in ASKED {
        for act in ["Load", "Load, Load", "listing"] {
            let asked = asked_by(act, situation);
            assert_eq!(
                asked.matches("load_guard(1)").count(),
                1,
                "{situation}, {act}"
            );
        }
    }
}

/// The net where a timed transition is asked about by the status of
/// another: `Scan` and `Ship` timed, `Ship` reading external state.
const BOTH_TIMED: &str = "scan_timed_higher_ship_timed_external";

/// The status of `Load` asks `Scan`'s priority and notes `Scan`'s wait
/// alone, leaving `Ship`, which reads external state, to be noted when it
/// is next read: as where only `Ship` is timed, it asks nothing of `Ship`.
/// The listing notes `Ship` as it comes to `Scan`'s wait. The guards of
/// `Scan` and `Ship` were asked as the net was built, noting both.
#[test]
fn a_timed_transition_asked_about_is_noted_alone() {
    assert_eq!(
        asked_by("Load", BOTH_TIMED),
        "load_guard(1) scan_priority(2)"
    );
    assert_eq!(
        asked_by("listing", BOTH_TIMED),
        "load_guard(1) scan_priority(2) ship_guard(3)"
    );
}

#[test]
fn the_status_of_one_transition_is_its_entry_in_the_listing() {
    for situation in ASKED
        .map(|(situation, ..)| situation)
        .into_iter()
        .chain([BOTH_TIMED])
    {
        for name in ["Load", "Scan", "Ship"] {
            let alone = parcels(situation, &Asked::default());
            let listed = parcels(situation, &Asked::default());
            let index = named(&listed, name).index() as usize;
            assert_eq!(
                alone.transition_status(named(&alone, name)),
                Some(listed.transition_statuses()[index].clone()),
                "{situation}, {name}"
            );
        }
    }
}

#[test]
fn load_s_status_says_what_outranks_it() {
    for (situation, outranker) in [
        ("no_priority", None),
        ("scan_higher", Some(("Scan", 5.0))),
        ("declared", Some(("Scan", 5.0))),
        ("declared_scan_refuses", Some(("Ship", 3.0))),
        ("declared_scan_fails_later", Some(("Ship", 3.0))),
    ] {
        let net = parcels(situation, &Asked::default());
        let status = net.transition_status(named(&net, "Load")).expect("Load");
        let told = status
            .outranked_by
            .map(|by| (by.transition, by.priority, by.firing));
        let expected = outranker.map(|(name, priority)| (named(&net, name), priority, None));
        assert!(status.enabled, "{situation}");
        assert_eq!(told, expected, "{situation}");
        assert_eq!(status.firable, outranker.is_none(), "{situation}");
    }
}

#[test]
fn an_unknown_id_has_no_status() {
    let net = parcels("no_priority", &Asked::default());
    assert_eq!(net.transition_status(TransitionId::new(3)), None);
}
