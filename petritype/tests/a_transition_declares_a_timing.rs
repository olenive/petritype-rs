//! A transition may declare a timing: a function handed the instant the
//! transition became enabled, its start, that answers the instant it is due.
//! The standard three, `after`, `every` and `daily_at`, carry their
//! arguments, each a fixed value or a net parameter; a designer's own is
//! named and asks for parameters as a guard does. A bad fixed argument is
//! refused as the net is built, and a parameter's value is checked as it is
//! read. A due instant is a whole millisecond, never before the start. A
//! timing that fails leaves its transition not firable, as a priority
//! function that fails does.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use petritype::drivers::{self, DriverError, Limits, Mode};
use petritype::{
    BuildError, Clock, EndReason, Filter, Guard, Lent, Net, NetBuilder, NetError, Offered,
    Parameter, PlaceRef, Priority, SelectionFault, Selector, TakeArc, Timing, TimingRefusal,
    TransitionId, WaitedForKind,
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
    b
}

/// `name`, with no input, timed by `timing`, in `b`.
fn timed(b: &mut NetBuilder, name: &str, timing: impl Into<Timing>) -> TransitionId {
    b.transition(name, (), (), || ())
        .inline()
        .timing(timing)
        .id()
}

/// The timing of `transition`, as the net tells it.
fn timing_of(net: &Net, transition: TransitionId) -> Option<Timing> {
    net.transitions()
        .find(|(id, _)| *id == transition)
        .and_then(|(_, info)| info.timing.cloned())
}

/// The refusal of a build of `b`, which must be a refused timing.
fn refused(b: NetBuilder) -> (String, TimingRefusal) {
    match b.build() {
        Err(BuildError::TimingRefused {
            transition,
            refusal,
            ..
        }) => (transition, *refusal),
        other => panic!("a timing refused, not {other:?}"),
    }
}

// ----- declared -------------------------------------------------------------

/// A timed transition tells its timing; an untimed one has none, and
/// nothing changes for it: it is firable at once and its firing tells no
/// due instant.
#[test]
fn a_transition_declares_its_timing_or_none() {
    let mut b = still();
    let send = timed(&mut b, "Send", Timing::after(secs(30)));
    let post = b.transition("Post", (), (), || ()).inline().id();
    let mut net = b.build().unwrap();
    assert_eq!(timing_of(&net, send), Some(Timing::after(secs(30))));
    assert_eq!(timing_of(&net, send).unwrap().to_string(), "after 30s");
    assert_eq!(timing_of(&net, post), None);
    assert_eq!(net.firable().unwrap(), [post], "Send is not due");
    let firing = net.fire(post).unwrap().unwrap();
    assert_eq!(firing.due_at(), None);
    assert_eq!(firing.launched_at(), Some(nine()));
}

/// A copy of a net is made from its definition, and keeps the timing.
#[cfg(feature = "serde")]
#[test]
fn a_copy_keeps_the_timing() {
    use petritype::{Params, Templates};
    let mut templates = Templates::new();
    templates.register("Post", |_: &Params| {
        let mut b = still();
        let mail = b.place::<u32>("Mail");
        b.serializable(mail);
        b.seed(mail, [1]);
        b.transition(
            "Send",
            (TakeArc::new(mail).named("mail"),),
            (),
            |_: Lent<u32>| {},
        )
        .timing(Timing::every(secs(300)).anchor(nine() + secs(7)));
        b.build()
    });
    let net = templates.build("Post", &Params::new()).unwrap();
    let send = net.transition_named("Send").unwrap();
    let declared = Timing::from(Timing::every(secs(300)).anchor(nine() + secs(7)));
    let copies = [
        net.duplicate().unwrap(),
        templates.restore(net.to_json().unwrap()).unwrap(),
    ];
    for copy in copies {
        assert_eq!(timing_of(&copy, send).as_ref(), Some(&declared));
        assert_eq!(
            copy.transition_status(send).unwrap().due,
            Some(nine() + secs(7))
        );
    }
}

// ----- arguments and parameters -----------------------------------------------

/// A standard timing's argument may be a net parameter, of the argument's
/// type, read when the due instant is worked out; a designer's timing asks
/// for parameters by name, as a guard does. The drawing shows a parameter in
/// angle brackets and a designer's function by its name.
#[test]
fn a_timing_reads_parameters_as_its_arguments() {
    let mut b = still();
    b.param("wait", secs(5));
    b.param("period", secs(60));
    b.param("from", nine() + secs(7));
    b.param("time", String::from("08:00"));
    b.param("offset", String::from("+01:00"));
    let after = timed(&mut b, "After", Timing::after(Parameter::named("wait")));
    let every = timed(
        &mut b,
        "Every",
        Timing::every(Parameter::named("period")).anchor(Parameter::named("from")),
    );
    let daily = timed(
        &mut b,
        "Daily",
        Timing::daily_at(Parameter::named("time"), Parameter::named("offset")),
    );
    let twice = timed(
        &mut b,
        "Twice",
        Timing::function(
            "twice the wait",
            ("wait",),
            |start: SystemTime, wait: &Duration| start.checked_add(*wait * 2),
        ),
    );
    let net = b.build().unwrap();
    assert_eq!(
        net.transition_status(after).unwrap().due,
        Some(nine() + secs(5))
    );
    assert_eq!(
        net.transition_status(every).unwrap().due,
        Some(nine() + secs(7))
    );
    assert_eq!(
        net.transition_status(daily).unwrap().due,
        Some(nine() + secs(22 * 3_600)),
        "08:00 at +01:00 is 07:00 UTC, tomorrow"
    );
    assert_eq!(
        net.transition_status(twice).unwrap().due,
        Some(nine() + secs(10))
    );
    let drawn: Vec<String> = [after, every, daily, twice]
        .into_iter()
        .map(|transition| timing_of(&net, transition).unwrap().to_string())
        .collect();
    assert_eq!(
        drawn,
        [
            "after <wait>",
            "every <period> from <from>",
            "daily at <time> <offset>",
            "twice the wait"
        ]
    );
    let function = timing_of(&net, twice).unwrap();
    let function = function.function_info().unwrap();
    assert_eq!(
        (function.name(), function.asks()),
        ("twice the wait", &["wait".to_owned()][..])
    );
}

/// A timing is handed the start and parameters and nothing else: a
/// designer's timing that asks for an arc's token, or a place, is refused as
/// the net is built.
#[test]
fn a_timing_reads_no_tokens_and_no_places() {
    let mut b = still();
    let mail = b.place::<u32>("Mail");
    b.transition(
        "Send",
        (TakeArc::new(mail).named("mail"),),
        (),
        |_: Lent<u32>| {},
    )
    .timing(Timing::function(
        "by the mail",
        ("mail",),
        |start: SystemTime, _: &u32| Some(start),
    ));
    let (transition, refusal) = refused(b);
    assert_eq!(transition, "Send");
    assert!(matches!(refusal, TimingRefusal::Function(_)), "{refusal:?}");
    assert!(refusal.to_string().contains("mail"), "{refusal}");

    let mut b = still();
    b.place::<u32>("Mail");
    timed(
        &mut b,
        "Send",
        Timing::function("by the place", ("Mail",), |start: SystemTime, _: &u32| {
            Some(start)
        }),
    );
    assert!(matches!(refused(b).1, TimingRefusal::Function(_)));
}

// ----- the standard three -------------------------------------------------------

/// `after` is due the length after the start, 0 included; `every` at the
/// first point strictly after the start on the grid from its anchor, the
/// epoch unless given, before the anchor as after it; `daily_at` at the
/// first instant strictly after the start with that time of day at that
/// offset.
#[test]
fn the_standard_three_are_due_as_their_arguments_say() {
    let mut b = still();
    let now = timed(&mut b, "Now", Timing::after(Duration::ZERO));
    let later = timed(&mut b, "Later", Timing::after(Duration::from_millis(1_500)));
    let every = timed(&mut b, "Every", Timing::every(secs(10)));
    let ahead = timed(
        &mut b,
        "Ahead",
        Timing::every(secs(60)).anchor(nine() + secs(3_607)),
    );
    let morning = timed(&mut b, "Morning", Timing::daily_at("08:00", "+01:00"));
    let lunch = timed(&mut b, "Lunch", Timing::daily_at("08:00:30", "-05:00"));
    let mut net = b.build().unwrap();
    let due = |transition| net.transition_status(transition).unwrap().due.unwrap();
    assert_eq!(due(now), nine(), "a length of 0 is due at the start");
    assert_eq!(due(later), nine() + Duration::from_millis(1_500));
    assert_eq!(due(every), nine() + secs(10), "strictly after the start");
    assert_eq!(
        due(ahead),
        nine() + secs(7),
        "a grid laid before its anchor too"
    );
    assert_eq!(due(morning), nine() + secs(22 * 3_600));
    assert_eq!(due(lunch), nine() + secs(4 * 3_600 + 30), "13:00:30 UTC");
    assert_eq!(net.firable().unwrap(), [now]);
    assert_eq!(net.fire(None).unwrap().unwrap().transition(), now);
}

/// A fixed argument a timing cannot have is refused as the net is built,
/// naming the transition and what is wrong; so is a parameter the net lacks
/// or has at another type, for a standard timing and a designer's alike.
#[test]
fn a_bad_argument_is_refused_as_the_net_is_built() {
    let one = |timing: Timing, param: Option<u32>| {
        let mut b = still();
        if let Some(value) = param {
            b.param("wait", value);
        }
        timed(&mut b, "Ping", timing);
        refused(b)
    };
    assert_eq!(
        one(Timing::every(Duration::ZERO).into(), None),
        ("Ping".to_owned(), TimingRefusal::ZeroLength)
    );
    assert_eq!(
        one(Timing::daily_at("8am", "+00:00"), None).1,
        TimingRefusal::TimeOfDay { text: "8am".into() }
    );
    assert_eq!(
        one(Timing::daily_at("08:00", "CET"), None).1,
        TimingRefusal::UtcOffset { text: "CET".into() }
    );
    assert_eq!(
        one(Timing::after(Parameter::named("wait")), None).1,
        TimingRefusal::NoSuchParameter {
            name: "wait".into()
        }
    );
    match one(Timing::after(Parameter::named("wait")), Some(5)).1 {
        TimingRefusal::ParameterType { name, wants, has } => {
            assert_eq!(name, "wait");
            assert!(wants.contains("Duration"), "{wants}");
            assert_eq!(has, "u32");
        }
        other => panic!("a parameter of another type, not {other:?}"),
    }
    let designer = || {
        Timing::function("later", ("wait",), |start: SystemTime, wait: &Duration| {
            start.checked_add(*wait)
        })
    };
    assert!(matches!(
        one(designer(), None).1,
        TimingRefusal::Function(_)
    ));
    assert!(matches!(
        one(designer(), Some(5)).1,
        TimingRefusal::Function(_)
    ));

    // The first such transition in declaration order is named.
    let mut b = still();
    timed(&mut b, "Fine", Timing::after(secs(1)));
    timed(&mut b, "First", Timing::every(Duration::ZERO));
    timed(&mut b, "Second", Timing::daily_at("25:00", "+00:00"));
    assert_eq!(refused(b), ("First".to_owned(), TimingRefusal::ZeroLength));
}

/// A parameter's value is checked when it is read: one the timing cannot
/// use fails it, and a value it can use works it out again.
#[test]
fn a_parameter_value_is_checked_as_it_is_read() {
    let mut b = still();
    b.param("period", Duration::ZERO);
    b.param("time", String::from("8am"));
    let every = timed(&mut b, "Every", Timing::every(Parameter::named("period")));
    let daily = timed(
        &mut b,
        "Daily",
        Timing::daily_at(Parameter::named("time"), "+00:00"),
    );
    let mut net = b
        .build()
        .expect("a parameter's value is not checked at the build");
    assert!(net.transition_status(every).unwrap().timing_failed);
    assert!(net.transition_status(daily).unwrap().timing_failed);
    net.set_param("period", secs(10)).unwrap();
    net.set_param("time", String::from("10:00")).unwrap();
    let status = net.transition_status(every).unwrap();
    assert!(!status.timing_failed);
    assert_eq!(status.due, Some(nine() + secs(10)));
    assert_eq!(
        net.transition_status(daily).unwrap().due,
        Some(nine() + secs(3_600))
    );
}

// ----- whole milliseconds ----------------------------------------------------------

/// A due instant is a whole millisecond: an answer between two is taken up
/// to the later, one on a millisecond is kept, and an answer before the
/// start is due at the start, firable at once.
#[test]
fn a_due_instant_is_a_whole_millisecond_never_before_the_start() {
    let answer = |name: &'static str, offset: i64| {
        Timing::function(name, (), move |start: SystemTime| {
            if offset < 0 {
                start.checked_sub(Duration::from_micros(offset.unsigned_abs()))
            } else {
                start.checked_add(Duration::from_micros(offset.unsigned_abs()))
            }
        })
    };
    let mut b = still();
    let nano = timed(&mut b, "Nano", Timing::after(Duration::from_nanos(1)));
    let micro = timed(&mut b, "Micro", answer("a microsecond on", 1));
    let half = timed(&mut b, "Half", answer("a millisecond and a half on", 1_500));
    let exact = timed(&mut b, "Exact", answer("a millisecond on", 1_000));
    let early = timed(&mut b, "Early", answer("five seconds before", -5_000_000));
    let mut net = b.build().unwrap();
    let ms = |n: u64| nine() + Duration::from_millis(n);
    assert_eq!(net.transition_status(nano).unwrap().due, Some(ms(1)));
    assert_eq!(net.transition_status(micro).unwrap().due, Some(ms(1)));
    assert_eq!(net.transition_status(half).unwrap().due, Some(ms(2)));
    assert_eq!(
        net.transition_status(exact).unwrap().due,
        Some(ms(1)),
        "never down, and never up past it"
    );
    assert_eq!(
        net.transition_status(early).unwrap().due,
        Some(nine()),
        "before the start is the start"
    );
    assert_eq!(net.firable().unwrap(), [early]);
    let firing = net.fire(None).unwrap().unwrap();
    assert_eq!(
        (firing.transition(), firing.due_at()),
        (early, Some(nine()))
    );
}

// ----- one name, one function ---------------------------------------------------------

/// One name names one function in a net across filters, guards,
/// priorities, the selector and timings; a timing used twice is one
/// function, and a standard function's name is no timing's.
#[test]
fn one_name_names_one_function_timings_included() {
    let later = || {
        Timing::function("later", (), |start: SystemTime| {
            start.checked_add(Duration::from_secs(1))
        })
    };
    let other = || {
        Timing::function("later", (), |start: SystemTime| {
            start.checked_add(Duration::from_secs(2))
        })
    };
    let duplicate = |b: NetBuilder| match b.build() {
        Err(BuildError::DuplicateFunctionName { name, .. }) => name,
        other => panic!("a duplicate name, not {other:?}"),
    };

    // One timing on two transitions, or one closure made twice: one
    // function.
    let mut b = still();
    let shared = later();
    timed(&mut b, "Ping", shared.clone());
    timed(&mut b, "Pong", shared);
    timed(&mut b, "Pang", later());
    b.build().expect("one function under one name");

    // Two closures under one name are two functions.
    let mut b = still();
    timed(&mut b, "Ping", later());
    timed(&mut b, "Pong", other());
    assert_eq!(duplicate(b), "later");

    let mut b = still();
    b.param("open", true);
    timed(&mut b, "Ping", later());
    b.transition("Pong", (), (), || ()).guard(Guard::function(
        "later",
        ("open",),
        |open: &bool| *open,
    ));
    assert_eq!(duplicate(b), "later", "a guard");

    let mut b = still();
    b.param("weight", 1.0_f64);
    timed(&mut b, "Ping", later());
    b.transition("Pong", (), (), || ())
        .priority(Priority::function("later", ("weight",), |weight: &f64| {
            *weight
        }));
    assert_eq!(duplicate(b), "later", "a priority");

    let mut b = still();
    timed(&mut b, "Ping", later());
    b.selector(Selector::function("later", (), |offered: &[Offered]| {
        offered.first().map(|o| o.transition)
    }));
    assert_eq!(duplicate(b), "later", "the selector");

    let mut b = still();
    timed(&mut b, "Ping", later());
    let mail = b.place::<u32>("Mail");
    b.transition(
        "Pong",
        (TakeArc::new(mail)
            .filter(Filter::function("later", |n: &u32| *n > 1))
            .named("mail"),),
        (),
        |_: Lent<u32>| {},
    );
    assert_eq!(duplicate(b), "later", "a filter");

    let mut b = still();
    timed(
        &mut b,
        "Ping",
        Timing::function("one_of", (), |start: SystemTime| Some(start)),
    );
    assert!(matches!(
        b.build(),
        Err(BuildError::StandardFunctionName { name, .. }) if name == "one_of"
    ));
}

/// A designer's timing may not take the name of a standard timing, `after`,
/// `every`, `daily_at` or `doubling`, which a drawing writes its row with;
/// a designer's function of another kind may.
#[test]
fn the_standard_timings_names_are_theirs() {
    for name in ["after", "every", "daily_at", "doubling"] {
        let mut b = still();
        timed(
            &mut b,
            "Ping",
            Timing::function(name, (), |start: SystemTime| Some(start)),
        );
        assert!(
            matches!(
                b.build(),
                Err(BuildError::StandardFunctionName { name: said, .. }) if said == name
            ),
            "{name}"
        );

        let mut b = still();
        let mail = b.place::<u32>("Mail");
        b.transition(
            "Post",
            (TakeArc::new(mail)
                .filter(Filter::function(name, |n: &u32| *n > 1))
                .named("mail"),),
            (),
            |_: Lent<u32>| {},
        );
        b.build()
            .unwrap_or_else(|error| panic!("{name}: a filter may: {error}"));

        let mut b = still();
        b.param("weight", 1.0_f64);
        b.transition("Pong", (), (), || ()).guard(Guard::function(
            name,
            ("weight",),
            |weight: &f64| *weight > 0.0,
        ));
        b.build()
            .unwrap_or_else(|error| panic!("{name}: a guard may: {error}"));

        let mut b = still();
        b.param("weight", 1.0_f64);
        b.transition("Pong", (), (), || ())
            .priority(Priority::function(name, ("weight",), |weight: &f64| {
                *weight
            }));
        b.build()
            .unwrap_or_else(|error| panic!("{name}: a priority may: {error}"));
    }
}

/// A changed parameter works the due instant out again, from the same
/// start; a parameter the timing does not read asks it nothing.
#[test]
fn a_changed_parameter_works_the_due_instant_out_again_from_the_same_start() {
    let calls = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&calls);
    let mut b = still();
    b.param("wait", secs(10));
    b.param("other", 1_u32);
    let after = timed(&mut b, "After", Timing::after(Parameter::named("wait")));
    let later = timed(
        &mut b,
        "Later",
        Timing::function(
            "later",
            ("wait",),
            move |start: SystemTime, wait: &Duration| {
                counted.fetch_add(1, Ordering::SeqCst);
                start.checked_add(*wait * 3)
            },
        ),
    );
    let mut net = b.build().unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(net.advance_to(nine() + secs(3)).unwrap(), nine() + secs(3));
    net.set_param("other", 2_u32).unwrap();
    assert_eq!(
        net.transition_status(later).unwrap().due,
        Some(nine() + secs(30))
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1, "not asked again");
    net.set_param("wait", secs(20)).unwrap();
    for transition in [after, later] {
        assert_eq!(
            net.transition_status(transition).unwrap().enabled_since,
            Some(nine()),
            "the same start"
        );
    }
    assert_eq!(
        net.transition_status(after).unwrap().due,
        Some(nine() + secs(20))
    );
    assert_eq!(
        net.transition_status(later).unwrap().due,
        Some(nine() + secs(60))
    );
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    // Earlier than the reading: due now, and firable.
    net.set_param("wait", secs(1)).unwrap();
    assert_eq!(
        net.transition_status(after).unwrap().due,
        Some(nine() + secs(1))
    );
    assert_eq!(net.firable().unwrap(), [after, later]);
}

/// A parameter that may cross a wire and holds a length crosses as a
/// number of seconds, and one that holds an instant as its text, as the
/// protocol writes them, both ways: a JSON command sets it so and is
/// written so, and anything else is refused, the parameter unchanged.
#[cfg(feature = "serde")]
#[test]
fn a_length_crosses_as_seconds_and_an_instant_as_its_text() {
    use petritype::serde_json::{Value, json};
    use petritype::{Command, CommandError, JsonCommand};

    let mut b = still();
    b.param("wait", secs(10));
    b.param("from", nine());
    let every = timed(
        &mut b,
        "Every",
        Timing::every(Parameter::named("wait")).anchor(Parameter::named("from")),
    );
    let mut net = b.build().unwrap();
    let set = |param: &str, value: Value| JsonCommand::SetParam {
        param: param.into(),
        value,
    };
    net.apply_json(set("wait", json!(2.5))).unwrap();
    net.apply_json(set("from", json!("2027-01-15T09:00:01.000Z")))
        .unwrap();
    assert_eq!(
        net.param::<Duration>("wait"),
        Some(&Duration::from_millis(2_500))
    );
    assert_eq!(
        net.transition_status(every).unwrap().due,
        Some(nine() + secs(1))
    );
    net.apply_json(set("wait", json!(4))).unwrap();
    net.apply_json(set("from", json!("2027-01-15T09:00:03Z")))
        .unwrap();
    assert_eq!(
        net.transition_status(every).unwrap().due,
        Some(nine() + secs(3))
    );
    for (param, value) in [
        ("wait", json!(-1)),
        ("wait", json!("4")),
        ("wait", json!({"secs": 4, "nanos": 0})),
        ("from", json!("2027-01-15")),
        ("from", json!(1_799_971_200)),
        ("from", json!("1969-12-31T23:59:59.000Z")),
    ] {
        assert!(
            matches!(
                net.apply_json(set(param, value.clone())),
                Err(CommandError::InvalidParam { .. })
            ),
            "{param}: {value}"
        );
    }
    assert_eq!(net.param::<Duration>("wait"), Some(&secs(4)));
    let written = |command: Command| -> Value {
        match command.to_json(&net).unwrap() {
            JsonCommand::SetParam { value, .. } => value,
            other => panic!("a parameter, not {other:?}"),
        }
    };
    assert_eq!(
        written(Command::set_param("wait", Duration::from_millis(1_500))),
        json!(1.5)
    );
    assert_eq!(
        written(Command::set_param(
            "from",
            nine() + Duration::from_millis(250)
        )),
        json!("2027-01-15T09:00:00.250Z")
    );
}

// ----- a timing that fails ----------------------------------------------------------

/// The last instant a `SystemTime` holds here, found by halving.
fn the_last_instant() -> SystemTime {
    let fits = |secs: u64, nanos: u32| {
        SystemTime::UNIX_EPOCH
            .checked_add(Duration::new(secs, nanos))
            .is_some()
    };
    let (mut low, mut high) = (0_u64, u64::MAX);
    while low < high {
        let mid = low + (high - low).div_ceil(2);
        if fits(mid, 0) {
            low = mid
        } else {
            high = mid - 1
        }
    }
    let (mut nanos, mut most) = (0_u32, 999_999_999_u32);
    while nanos < most {
        let mid = nanos + (most - nanos).div_ceil(2);
        if fits(low, mid) {
            nanos = mid
        } else {
            most = mid - 1
        }
    }
    SystemTime::UNIX_EPOCH + Duration::new(low, nanos)
}

/// A designer's timing that answers an instant the clock cannot keep, one
/// it cannot take up to a whole millisecond, has failed, as one that
/// answers none.
#[test]
fn a_timing_that_answers_an_instant_the_clock_cannot_keep_fails() {
    let last = the_last_instant();
    assert_ne!(
        last.duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .subsec_nanos()
            % 1_000_000,
        0,
        "the last instant is no whole millisecond"
    );
    let mut b = still();
    let failing = timed(
        &mut b,
        "Last",
        Timing::function("last", (), move |_: SystemTime| Some(last)),
    );
    let net = b.build().unwrap();
    let status = net.transition_status(failing).unwrap();
    assert!(status.timing_failed);
    assert_eq!(status.due, None);
}

/// The last instant a net's clock keeps is 9999-12-31T23:59:59.999Z: a
/// timing that answers a later one has failed, a designer's that answers
/// it or a standard one that works it out, also one that answers a
/// fraction of a millisecond after it, which is taken up, and it is never
/// due: `advance` has nothing to go to. One that answers the last instant
/// itself is due then.
#[test]
fn a_timing_past_the_last_instant_a_clock_keeps_fails() {
    let last = SystemTime::UNIX_EPOCH + Duration::from_millis(253_402_300_799_999);
    let answers = |instant: SystemTime| move |_: SystemTime| Some(instant);
    let mut b = still();
    let at_last = timed(
        &mut b,
        "AtLast",
        Timing::function("at last", (), answers(last)),
    );
    let past = timed(
        &mut b,
        "Past",
        Timing::function("past", (), answers(last + Duration::from_millis(1))),
    );
    let just_past = timed(
        &mut b,
        "JustPast",
        Timing::function("just past", (), answers(last + Duration::from_nanos(1))),
    );
    let to_last = last.duration_since(nine()).unwrap();
    let after_to_last = timed(&mut b, "AfterToLast", Timing::after(to_last));
    let after_past = timed(
        &mut b,
        "AfterPast",
        Timing::after(to_last + Duration::from_millis(1)),
    );
    let net = b.build().unwrap();
    for (transition, fails) in [
        (at_last, false),
        (past, true),
        (just_past, true),
        (after_to_last, false),
        (after_past, true),
    ] {
        let status = net.transition_status(transition).unwrap();
        assert_eq!(status.timing_failed, fails, "{transition:?}");
        assert_eq!(status.due, (!fails).then_some(last), "{transition:?}");
    }
    let mut b = still();
    timed(
        &mut b,
        "Past",
        Timing::function("past", (), answers(last + Duration::from_millis(1))),
    );
    let mut net = b.build().unwrap();
    assert_eq!(net.next_due(), None, "never due");
    assert!(matches!(net.advance(), Err(NetError::NothingDue)));
}

/// A transition whose timing failed keeps the priority of its binding,
/// and is told what outranks it, in the listing and in its own status: a
/// firable transition of higher priority, or a firing in flight there. It
/// is not firable, and holds a lower one back no more than one not yet due
/// does.
#[test]
fn a_transition_whose_timing_failed_tells_its_priority_and_what_outranks_it() {
    type Answers = fn(SystemTime) -> Option<SystemTime>;
    let none: Answers = |_| None;
    let panics: Answers = |_| panic!("no oven");
    for answers in [none, panics] {
        for coal in [vec![1_u32], Vec::new()] {
            let mut b = still();
            let bunker = b.place::<u32>("Coal");
            b.seed(bunker, coal.clone());
            let bake = b
                .transition("Bake", (), (), || ())
                .timing(Timing::function("oven", (), answers))
                .priority(1.0)
                .id();
            let stoke = b
                .transition(
                    "Stoke",
                    (TakeArc::new(bunker).named("coal"),),
                    (),
                    |_: Lent<u32>| (),
                )
                .priority(2.0)
                .waits_for_launch()
                .id();
            let sweep = b.transition("Sweep", (), (), || ()).id();
            let mut net = b.build().unwrap();
            let told = |net: &Net| {
                let one = net.transition_status(bake).unwrap();
                let all = net.transition_statuses();
                assert_eq!(all[bake.index() as usize], one, "alike in both");
                assert!(one.enabled && one.timing_failed && !one.firable);
                assert_eq!((one.priority, one.due), (Some(1.0), None));
                one.outranked_by
                    .map(|by| (by.transition, by.priority, by.firing))
            };
            if coal.is_empty() {
                assert_eq!(told(&net), None, "nothing firable is above it");
                assert!(net.transition_status(sweep).unwrap().firable);
                continue;
            }
            assert_eq!(told(&net), Some((stoke, 2.0, None)));
            let firing = net.fire(stoke).unwrap().expect("reserved");
            assert_eq!(told(&net), None, "a reservation holds nothing back");
            net.launch(firing.id(), petritype::control::Value::None)
                .unwrap();
            // In flight until a call lands it, and no reading does.
            assert_eq!(told(&net), Some((stoke, 2.0, Some(firing.id()))));
        }
    }
}

/// A timing that fails, whether its function answers none, panics, or a
/// parameter it reads holds a value it cannot use, is treated as a failing
/// priority function is: its transition is not firable, its standing says
/// so, and a choice or a run that meets it fails, naming it.
#[test]
fn a_timing_that_fails_is_treated_as_a_failing_priority() {
    let never = Timing::function("never", (), |_: SystemTime| None);
    let panics = Timing::function("panics", (), |_: SystemTime| -> Option<SystemTime> {
        panic!("a timing that panics")
    });
    for (name, timing) in [("Never", never), ("Panics", panics)] {
        let mut b = still();
        let failing = timed(&mut b, name, timing);
        let post = b.transition("Post", (), (), || ()).inline().id();
        let mut net = b.build().unwrap();
        let status = net.transition_status(failing).unwrap();
        assert!(status.timing_failed, "{name}");
        assert_eq!(status.enabled_since, Some(nine()), "{name}: enabled");
        assert_eq!(status.due, None, "{name}");
        assert!(!net.transition_status(post).unwrap().timing_failed);
        let statuses = net.transition_statuses();
        let stood = &statuses[failing.index() as usize];
        assert!(stood.timing_failed, "{name}");
        assert!(!stood.firable && !stood.priority_failed, "{name}");
        assert_eq!((stood.priority, stood.due), (Some(0.0), None), "{name}");
        assert_eq!(stood.enabled_since, Some(nine()), "{name}");
        let is_timing_failed = |why: &SelectionFault| {
            matches!(why, SelectionFault::TimingFailed { transition, name: said }
                if *transition == failing && said == name)
        };
        match net.firable() {
            Err(failed) => assert!(is_timing_failed(&failed.why), "{name}: {failed}"),
            other => panic!("{name}: the choice cannot be made, not {other:?}"),
        }
        // A panic is told in its own words, as a panicking wait's is.
        let words = match name {
            "Panics" => " panicked: a timing that panics",
            _ => {
                " failed: it answered no instant it is due, so no transition can be chosen \
                  until it does"
            }
        };
        match net.fire(None) {
            Err(NetError::SelectionFailed(failed)) => {
                assert!(is_timing_failed(&failed.why), "{name}: {failed}");
                assert_eq!(
                    failed.to_string(),
                    format!("the timing of transition {name:?} ({failing:?}){words}")
                );
            }
            other => panic!("{name}: the choice cannot be made, not {other:?}"),
        }
        assert!(matches!(
            net.fire(failing),
            Err(NetError::SelectionFailed(failed)) if is_timing_failed(&failed.why)
        ));
        match drivers::run(&mut net, Mode::Sequential, Limits::default()) {
            Err(DriverError::SelectionFailed { error, summary }) => {
                assert!(is_timing_failed(&error.why), "{name}: {error}");
                assert!(error.to_string().ends_with(words), "{name}: {error}");
                assert_eq!(summary.counts.launched, 0);
            }
            other => panic!("{name}: the run stops on the choice, not {other:?}"),
        }
        assert_eq!(net.counts().launched, 0, "{name}: nothing fired");
    }

    // One whose parameter's value it panicked at tells the panic no longer
    // once it answers no instant at another.
    let mut b = still();
    b.param("proof", 0_u32);
    timed(
        &mut b,
        "Prove",
        Timing::function(
            "proof",
            ("proof",),
            |_: SystemTime, &proof: &u32| -> Option<SystemTime> {
                assert!(proof > 0, "no proof");
                None
            },
        ),
    );
    let mut net = b.build().unwrap();
    let said = |net: &Net| net.firable().unwrap_err().to_string();
    assert!(
        said(&net).ends_with(" panicked: no proof"),
        "{}",
        said(&net)
    );
    net.set_param("proof", 1_u32).unwrap();
    assert!(
        said(&net).contains("it answered no instant"),
        "{}",
        said(&net)
    );

    // A parameter that holds what the timing cannot use: fixed, it fires.
    let mut b = still();
    b.param("period", Duration::ZERO);
    let every = timed(&mut b, "Every", Timing::every(Parameter::named("period")));
    let mut net = b.build().unwrap();
    assert!(matches!(
        net.fire(None),
        Err(NetError::SelectionFailed(failed))
            if matches!(failed.why, SelectionFault::TimingFailed { transition, .. } if transition == every)
    ));
    net.set_param("period", secs(10)).unwrap();
    assert!(!net.transition_status(every).unwrap().timing_failed);
    assert_eq!(net.fire(None).unwrap(), None, "not due yet");
    assert_eq!(net.advance().unwrap(), nine() + secs(10));
    assert_eq!(
        net.fire(None).unwrap().unwrap().due_at(),
        Some(nine() + secs(10))
    );
}

// ----- a timing that failed is asked again ------------------------------------------

/// Every piece of work of a net: what it is told by here.
const PIECES_OF_WORK: [&str; 7] = [
    "a step",
    "a fire",
    "a concurrent run",
    "a sequential run",
    "every status",
    "one status",
    "what is firable",
];

/// What a test asks of a designer's timing, due ten minutes after its start.
#[derive(Clone)]
struct Schedule {
    /// The start the function was handed at each call.
    starts: Arc<Mutex<Vec<SystemTime>>>,
    /// Whether the function fails.
    fails: Arc<AtomicBool>,
}

const TEN_MINUTES: Duration = Duration::from_secs(600);

impl Schedule {
    fn failing() -> Schedule {
        Schedule {
            starts: Arc::default(),
            fails: Arc::new(AtomicBool::new(true)),
        }
    }

    fn timing(&self) -> Timing {
        let Schedule { starts, fails } = self.clone();
        Timing::function("in ten minutes", (), move |start: SystemTime| {
            starts.lock().unwrap().push(start);
            if fails.load(Ordering::SeqCst) {
                std::panic::panic_any("the carrier has no answer".to_owned());
            }
            start.checked_add(TEN_MINUTES)
        })
    }

    fn answers_from_now_on(&self) {
        self.fails.store(false, Ordering::SeqCst);
    }

    /// The starts of the calls since this was last asked, in order.
    fn asked(&self) -> Vec<SystemTime> {
        std::mem::take(&mut *self.starts.lock().unwrap())
    }
}

/// `Orders` holds an order, which `Ship` takes when its [`Schedule`] says, on a
/// clock that stands still at nine.
struct Shop {
    net: Net,
    ship: TransitionId,
    schedule: Schedule,
}

impl Shop {
    /// The shop, whose function fails as the net is built, asked once there. The
    /// calls are counted from then on.
    fn failing() -> Shop {
        let schedule = Schedule::failing();
        let (net, ship) = Shop::net(still(), schedule.timing());
        assert_eq!(schedule.asked(), [nine()], "as the net is built");
        Shop {
            net,
            ship,
            schedule,
        }
    }

    fn net(mut b: NetBuilder, timing: impl Into<Timing>) -> (Net, TransitionId) {
        let orders = b.place::<u32>("Orders");
        b.seed(orders, [1]);
        let ship = b
            .transition(
                "Ship",
                (TakeArc::new(orders).named("order"),),
                (),
                |_: Lent<u32>| {},
            )
            .inline()
            .timing(timing)
            .id();
        let mut net = b.build().unwrap();
        net.check_kept_answers(false);
        (net, ship)
    }

    fn asked(&self) -> usize {
        self.schedule.starts.lock().unwrap().len()
    }
}

/// One piece of work of `net`: the words `Ship`'s timing fails with, if it does. A
/// status says that it failed, and has no words for it.
fn piece_of_work(net: &mut Net, ship: TransitionId, piece: &str) -> Result<(), Option<String>> {
    let said = |error: &dyn std::fmt::Display| Some(error.to_string());
    let mut run = |mode| match drivers::run(net, mode, Limits::default()) {
        Err(DriverError::SelectionFailed { error, .. }) => Err(said(&error)),
        other => {
            other.unwrap();
            Ok(())
        }
    };
    match piece {
        "a step" => net.step().map(drop).map_err(|error| said(&error)),
        "a fire" => net.fire(None).map(drop).map_err(|error| said(&error)),
        "a concurrent run" => run(Mode::Concurrent),
        "a sequential run" => run(Mode::Sequential),
        "what is firable" => net.firable().map(drop).map_err(|error| said(&error)),
        _ => {
            let status = match piece {
                "every status" => net.transition_statuses().remove(ship.index() as usize),
                _ => net.transition_status(ship).unwrap(),
            };
            assert!(status.enabled, "{piece}");
            assert_eq!(status.due.is_none(), status.timing_failed, "{piece}");
            if status.timing_failed {
                Err(None)
            } else {
                Ok(())
            }
        }
    }
}

/// Asserts that a piece of work met the failure of the function itself.
fn met_the_failure(met: Result<(), Option<String>>, piece: &str) {
    match met {
        Err(Some(said)) => assert!(
            said.ends_with(" panicked: the carrier has no answer"),
            "{piece}: {said}"
        ),
        Err(None) => assert!(piece.ends_with("status"), "{piece}"),
        Ok(()) => panic!("{piece} met no failure"),
    }
}

/// The first piece of work asks again the timing that failed as the net was built,
/// and each later piece asks it once until it answers. An answer stands.
#[test]
fn a_timing_that_failed_is_asked_again_in_a_new_piece_of_work() {
    for piece in PIECES_OF_WORK {
        // It fails once, and then answers.
        let mut shop = Shop::failing();
        met_the_failure(piece_of_work(&mut shop.net, shop.ship, piece), piece);
        assert_eq!(shop.asked(), 1, "{piece}");
        shop.schedule.answers_from_now_on();
        for _ in 0..4 {
            assert_eq!(
                piece_of_work(&mut shop.net, shop.ship, piece),
                Ok(()),
                "{piece}"
            );
            assert_eq!(shop.asked(), 2, "{piece}");
            assert_eq!(shop.net.counts().launched, 0, "{piece}: not due yet");
        }
        assert_eq!(shop.net.advance().unwrap(), nine() + TEN_MINUTES, "{piece}");
        assert_eq!(shop.net.firable().unwrap(), [shop.ship], "{piece}");
        piece_of_work(&mut shop.net, shop.ship, piece).unwrap();
        if shop.net.counts().launched == 0 {
            assert!(piece.ends_with("status") || piece == "what is firable");
            shop.net.step().unwrap();
        }
        assert_eq!(shop.net.counts().launched, 1, "{piece}");
        assert_eq!(shop.asked(), 2, "{piece}");

        // It fails every time.
        let mut shop = Shop::failing();
        for times in 1..=3 {
            met_the_failure(piece_of_work(&mut shop.net, shop.ship, piece), piece);
            assert_eq!(shop.asked(), times, "{piece}");
        }
    }
}

#[test]
fn a_timing_asked_again_after_a_failure_is_handed_the_same_start() {
    for piece in PIECES_OF_WORK {
        let mut shop = Shop::failing();
        met_the_failure(piece_of_work(&mut shop.net, shop.ship, piece), piece);
        shop.net.advance_by(secs(60)).unwrap();
        shop.schedule.answers_from_now_on();
        piece_of_work(&mut shop.net, shop.ship, piece).unwrap();
        assert_eq!(shop.schedule.asked(), [nine(), nine()], "{piece}");
        let status = shop.net.transition_status(shop.ship).unwrap();
        assert_eq!(status.enabled_since, Some(nine()), "{piece}");
        assert_eq!(status.due, Some(nine() + TEN_MINUTES), "{piece}");
    }
}

/// The parameter's type holds no length below 0. A length so long that no clock
/// keeps the due instant is a value the timing cannot use.
#[test]
fn a_timing_that_cannot_use_its_parameter_is_asked_again_when_the_parameter_changes() {
    for piece in PIECES_OF_WORK {
        let mut b = still();
        b.param("wait", secs(1 << 40));
        let (mut net, ship) = Shop::net(b, Timing::after(Parameter::named("wait")));
        match piece_of_work(&mut net, ship, piece) {
            Err(Some(said)) => assert!(said.contains("it answered no instant"), "{said}"),
            other => assert_eq!(other, Err(None), "{piece}"),
        }
        net.advance_by(secs(60)).unwrap();
        net.set_param("wait", secs(300)).unwrap();
        piece_of_work(&mut net, ship, piece).unwrap();
        let status = net.transition_status(ship).unwrap();
        assert_eq!(status.due, Some(nine() + secs(300)), "{piece}");
    }
}

/// `Vans` holds a van, a [`Shop`] of its own whose timing failed as it came to stand
/// there, on a clock that stands still at nine.
struct Depot {
    net: Net,
    vans: PlaceRef<Net>,
    ship: TransitionId,
    schedule: Schedule,
}

impl Depot {
    fn failing() -> Depot {
        let Shop {
            net: van,
            ship,
            schedule,
        } = Shop::failing();
        let mut b = still();
        b.exposed();
        let vans = b.place_nested::<Net>("Vans");
        b.seed(vans, [van]);
        let mut net = b.build().unwrap();
        net.check_kept_answers(false);
        // The calls are counted once the van stands in the depot.
        schedule.asked();
        Depot {
            net,
            vans,
            ship,
            schedule,
        }
    }

    fn due(&self) -> Option<SystemTime> {
        let (van, _) = self.net.tokens(self.vans.id()).next().unwrap();
        let van = self.net.nested(self.vans.id(), van).unwrap()[0].1;
        van.transition_status(self.ship).unwrap().due
    }
}

#[test]
fn a_net_inside_whose_timing_failed_is_asked_again_in_a_new_piece_of_work() {
    for piece in ["a fire", "a sequential run", "a concurrent run"] {
        // It fails every time.
        let mut depot = Depot::failing();
        for _ in 0..3 {
            met_the_failure(piece_of_work(&mut depot.net, depot.ship, piece), piece);
        }
        assert_eq!(depot.schedule.asked(), [nine(); 3], "{piece}");

        // It fails once, and then answers.
        let mut depot = Depot::failing();
        met_the_failure(piece_of_work(&mut depot.net, depot.ship, piece), piece);
        depot.schedule.asked();
        depot.schedule.answers_from_now_on();
        piece_of_work(&mut depot.net, depot.ship, piece).unwrap();
        assert_eq!(depot.schedule.asked(), [nine()], "{piece}");
        assert_eq!(depot.due(), Some(nine() + TEN_MINUTES), "{piece}");
        let ended = drivers::run(&mut depot.net, Mode::Concurrent, Limits::default()).unwrap();
        assert_eq!(ended.reasons, [EndReason::Waiting], "{piece}");
        let waits: Vec<_> = ended.waits_for.iter().map(|on| (on.kind, on.at)).collect();
        assert_eq!(
            waits,
            [(WaitedForKind::Clock, Some(nine() + TEN_MINUTES))],
            "{piece}"
        );
        for _ in 0..3 {
            piece_of_work(&mut depot.net, depot.ship, piece).unwrap();
        }
        assert_eq!(depot.schedule.asked(), [], "{piece}");
    }
}

/// Each tree numbers its own pieces of work, so the timing fails in the first of the
/// depot's, or in a later one.
#[test]
fn a_net_taken_out_of_its_tree_after_its_timing_failed_is_asked_again() {
    for pieces in 1..=4 {
        let mut depot = Depot::failing();
        for _ in 0..pieces {
            met_the_failure(
                piece_of_work(&mut depot.net, depot.ship, "a fire"),
                "a fire",
            );
        }
        let mut van = depot.net.take(depot.vans, 1).pop().expect("the van");
        depot.schedule.asked();
        depot.schedule.answers_from_now_on();
        van.advance_by(secs(60)).unwrap();
        assert_eq!(van.step().unwrap(), []);
        assert_eq!(depot.schedule.asked(), [nine()], "the start it had");
        let status = van.transition_status(depot.ship).unwrap();
        assert_eq!(status.due, Some(nine() + TEN_MINUTES), "{pieces}");
    }
}

/// What a fire of `Pack` by name asks the timing of `Ship`, which failed and
/// which `Pack` outranks, with the check of kept answers on where `checks`.
fn a_fire_by_name_beside_a_failed_timing(checks: bool) -> Vec<SystemTime> {
    let schedule = Schedule::failing();
    let mut b = still();
    let orders = b.place::<u32>("Orders");
    b.seed(orders, [1, 2]);
    let mut taking = |name: &str, timing: Timing, priority: f64| {
        let arcs = (TakeArc::new(orders).named("order"),);
        (b.transition(name, arcs, (), |_: Lent<u32>| {}).inline())
            .timing(timing)
            .priority(priority)
            .id()
    };
    let pack = taking("Pack", Timing::after(Duration::ZERO), 2.0);
    let ship = taking("Ship", schedule.timing(), 1.0);
    let mut net = b.build().unwrap();
    net.check_kept_answers(checks);
    assert!(net.transition_status(ship).unwrap().timing_failed);
    schedule.asked();
    let fired = net.fire(pack).unwrap().expect("named");
    assert_eq!(fired.transition(), pack);
    assert_eq!(net.counts().landed, 1);
    schedule.asked()
}

#[test]
fn a_fire_by_name_asks_no_failed_timing_that_it_does_not_need() {
    assert_eq!(a_fire_by_name_beside_a_failed_timing(false), []);
}

/// The fire begins a piece of work, in which the check runs.
#[test]
fn a_fire_by_name_with_the_check_of_what_a_net_keeps_on_asks_no_failed_timing_that_it_does_not_need()
 {
    assert_eq!(a_fire_by_name_beside_a_failed_timing(true), []);
}

/// The check asks every other function of the net again.
#[test]
fn the_check_of_what_a_net_keeps_passes_over_a_timing_that_failed_and_would_answer_now() {
    let mut shop = Shop::failing();
    shop.net.check_kept_answers(true);
    assert!(shop.net.transition_statuses()[0].timing_failed);
    shop.schedule.asked();
    shop.schedule.answers_from_now_on();
    assert_eq!(shop.net.next_due(), None);
    assert_eq!(shop.schedule.asked(), []);
}

/// A net made by `b` and by two transitions given one `timing`: `Ship`, which takes
/// from `Orders`, where one stands, and `Bill`, which takes from `Bills`, where
/// `bills` stand; and the place `Bills`.
fn given_to_two(
    mut b: NetBuilder,
    timing: &Timing,
    bills: &[u32],
) -> (Net, [TransitionId; 2], PlaceRef<u32>) {
    b.exposed();
    let orders = b.place::<u32>("Orders");
    let to_send = b.place::<u32>("Bills");
    b.seed(orders, [1]);
    b.seed(to_send, bills.iter().copied());
    let both = [("Ship", orders), ("Bill", to_send)].map(|(name, from)| {
        let arcs = (TakeArc::new(from).named("token"),);
        (b.transition(name, arcs, (), |_: Lent<u32>| {}).inline())
            .timing(timing.clone())
            .id()
    });
    let mut net = b.build().unwrap();
    net.check_kept_answers(false);
    (net, both, to_send)
}

/// When each of `both` is due.
fn due(net: &Net, both: [TransitionId; 2]) -> [Option<SystemTime>; 2] {
    both.map(|each| net.transition_status(each).unwrap().due)
}

#[test]
fn a_timing_given_to_two_transitions_is_asked_once_for_both() {
    let of_two = |bills: &[u32]| {
        let schedule = Schedule::failing();
        let (net, both, to_send) = given_to_two(still(), &schedule.timing(), bills);
        (net, both, to_send, schedule)
    };
    for piece in PIECES_OF_WORK {
        let (mut net, both, _, schedule) = of_two(&[1]);
        assert_eq!(schedule.asked(), [nine()], "{piece}: as it is built");
        for _ in 0..2 {
            met_the_failure(piece_of_work(&mut net, both[0], piece), piece);
            assert_eq!(schedule.asked(), [nine()], "{piece}");
        }
        schedule.answers_from_now_on();
        piece_of_work(&mut net, both[0], piece).unwrap();
        for each in both {
            let status = net.transition_status(each).unwrap();
            assert_eq!(status.due, Some(nine() + TEN_MINUTES), "{piece}");
        }
        assert_eq!(schedule.asked(), [nine()], "{piece}");

        // `Bill` becomes enabled a minute after `Ship`.
        let (mut net, both, to_send, schedule) = of_two(&[]);
        let later = nine() + secs(60);
        net.advance_by(secs(60)).unwrap();
        net.put(to_send, 1);
        assert_eq!(schedule.asked(), [nine(), later], "{piece}");
        schedule.answers_from_now_on();
        piece_of_work(&mut net, both[0], piece).unwrap();
        for (each, start) in both.into_iter().zip([nine(), later]) {
            let status = net.transition_status(each).unwrap();
            assert_eq!(status.due, Some(start + TEN_MINUTES), "{piece}");
        }
        assert_eq!(schedule.asked(), [nine(), later], "{piece}");
    }
}

/// A program's put is no piece of work, so a failure from before it stands for the
/// transition that the put enables. The next piece of work asks once for both.
#[test]
fn a_timing_that_failed_is_not_asked_again_for_a_transition_that_a_put_enables() {
    for piece in [None].into_iter().chain(PIECES_OF_WORK.map(Some)) {
        let schedule = Schedule::failing();
        let (mut net, both, to_send) = given_to_two(still(), &schedule.timing(), &[]);
        if let Some(piece) = piece {
            met_the_failure(piece_of_work(&mut net, both[0], piece), piece);
        }
        schedule.asked();
        net.put(to_send, 1);
        assert_eq!(schedule.asked(), [], "failed in {piece:?}");
        let failed = net
            .transition_statuses()
            .iter()
            .map(|status| status.timing_failed)
            .collect::<Vec<_>>();
        assert_eq!(failed, [true, true], "{piece:?}");
        assert_eq!(schedule.asked(), [nine()], "{piece:?}: a new piece of work");
    }
}

/// `Pack`, which has no timing, is fired by name, a piece of work that has no need of
/// the timing that failed before it. The put comes after that piece of work.
#[test]
fn a_timing_that_failed_before_the_last_piece_of_work_is_asked_for_a_transition_that_a_put_enables()
{
    let schedule = Schedule::failing();
    let mut b = still();
    let parcels = b.place::<u32>("Parcels");
    b.seed(parcels, [1]);
    let arcs = (TakeArc::new(parcels).named("parcel"),);
    let pack = b
        .transition("Pack", arcs, (), |_: Lent<u32>| {})
        .inline()
        .id();
    let (mut net, _, to_send) = given_to_two(b, &schedule.timing(), &[]);
    schedule.asked();
    net.fire(pack).unwrap().expect("named");
    assert_eq!(schedule.asked(), []);
    net.put(to_send, 1);
    assert_eq!(schedule.asked(), [nine()]);
}

#[test]
fn a_parameter_that_a_shared_timing_reads_asks_it_once_when_it_is_set() {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let noted = Arc::clone(&asked);
    let timing = Timing::function(
        "after the wait",
        ("wait",),
        move |start: SystemTime, wait: &Duration| {
            noted.lock().unwrap().push((start, *wait));
            start.checked_add(*wait)
        },
    );
    let mut b = still();
    b.param("wait", secs(60));
    let (mut net, both, _) = given_to_two(b, &timing, &[1]);
    assert_eq!(due(&net, both), [Some(nine() + secs(60)); 2]);
    asked.lock().unwrap().clear();
    net.set_param("wait", secs(300)).unwrap();
    assert_eq!(*asked.lock().unwrap(), [(nine(), secs(300))]);
    assert_eq!(due(&net, both), [Some(nine() + secs(300)); 2]);
    assert_eq!(asked.lock().unwrap().len(), 1);
}

/// `Post`, by a timing of its own, starts between the two.
#[test]
fn a_shared_timing_is_asked_again_for_a_later_start() {
    let schedule = Schedule::failing();
    schedule.answers_from_now_on();
    let mut b = still();
    let letters = b.place::<u32>("Letters");
    let arcs = (TakeArc::new(letters).named("letter"),);
    let post = (b.transition("Post", arcs, (), |_: Lent<u32>| {}).inline())
        .timing(Timing::after(secs(30)))
        .id();
    let (mut net, both, to_send) = given_to_two(b, &schedule.timing(), &[]);
    assert_eq!(schedule.asked(), [nine()]);
    let later = nine() + secs(60);
    net.advance_by(secs(60)).unwrap();
    net.put(letters, 1);
    let status = net.transition_status(post).unwrap();
    assert_eq!(status.enabled_since, Some(later));
    assert_eq!(schedule.asked(), []);
    net.put(to_send, 1);
    assert_eq!(schedule.asked(), [later]);
    let expected = [nine() + TEN_MINUTES, later + TEN_MINUTES];
    assert_eq!(due(&net, both), expected.map(Some));
}
