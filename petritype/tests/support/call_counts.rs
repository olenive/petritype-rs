//! What the tests that record the calls of a designer's functions share:
//! the record ([`Calls`]), the nets whose functions write to it
//! ([`net_of`], one for each name in [`SITUATIONS`]), and the comparison
//! of a record with the calls a test expects ([`check`]). An act of
//! several calls of the program marks where each begins ([`NEXT_CALL`]).
//!
//! Every counted function of these nets does one thing beside answering:
//! it records its call with the arguments it was handed. So a record says
//! what the library asked, about which tokens, in which order, and where
//! it asked the same question twice.

#![allow(dead_code, reason = "each test binary uses the parts it needs")]

use std::fmt::{self, Write as _};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use petritype::priority::{Offered, Selector};
use petritype::{
    Clock, ExternalState, Filter, Guard, InhibitorArc, Lent, Net, NetBuilder, PlaceRef, Placement,
    PlacementFunction, Priority, ReadArc, SurveyArc, TakeArc, Timing, TransitionBuilder,
};

// ----- the record of calls ----------------------------------------------------

/// One call of a designer's function: its kind and the arguments it was
/// handed, written `guard(1)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Call {
    pub function: &'static str,
    pub arguments: String,
}

impl Call {
    /// Whether this is no call but the mark where the program's next call
    /// begins ([`Calls::next_call`]).
    pub fn is_next_call(&self) -> bool {
        self.function == NEXT_CALL
    }
}

impl fmt::Display for Call {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.is_next_call() {
            return f.write_str(NEXT_CALL);
        }
        write!(f, "{}({})", self.function, self.arguments)
    }
}

/// How a record and a test write where the program's next call begins.
pub const NEXT_CALL: &str = "|";

/// The calls of the designer's functions, in the order made. Its clones
/// are the same record.
#[derive(Clone, Default)]
pub struct Calls(Arc<Mutex<Vec<Call>>>);

impl Calls {
    pub fn new() -> Calls {
        Calls::default()
    }

    /// What a designer's function does first: records one call of
    /// `function` with `arguments`.
    pub fn record(&self, function: &'static str, arguments: impl fmt::Display) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(Call {
                function,
                arguments: arguments.to_string(),
            });
    }

    /// Marks where the program's next call begins: a new piece of work, in
    /// which what reads external state is asked again.
    pub fn next_call(&self) {
        self.record(NEXT_CALL, "");
    }

    /// The calls recorded since the last take, in order, and the record
    /// emptied.
    pub fn take(&self) -> Vec<Call> {
        std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

// ----- the nets ---------------------------------------------------------------

/// The situations, by name: each a small net in a state, built by
/// [`net_of`] and brought to its state by the test.
pub const SITUATIONS: [&str; 10] = [
    CAN_LAUNCH,
    SECOND_TOKEN_ACCEPTED,
    GUARD_SAYS_NO,
    TOKEN_IN_USE,
    OUTPUT_PLACE_FULL,
    TWO_ARCS,
    AUTO_CONCURRENCY_TWO,
    TIMED,
    INHIBITOR_AND_SURVEY,
    NET_INSIDE,
];

/// Jobs 1 and 2, and the guard passes the first: `Work` takes job 1. Its
/// transition function and placement function are recorded too.
pub const CAN_LAUNCH: &str = "can_launch";
/// Jobs 1 and 2: the guard refuses the first and passes the second.
pub const SECOND_TOKEN_ACCEPTED: &str = "second_token_accepted";
/// Job 1, which the guard refuses: `Work` is not enabled.
pub const GUARD_SAYS_NO: &str = "guard_says_no";
/// Job 1, which a firing of `Look` in flight reads: `Work` is enabled and
/// waits for a free token. The test fires `Look`.
pub const TOKEN_IN_USE: &str = "token_in_use";
/// Job 1, and `Done`, of capacity 1, holds a token: `Work` is not enabled.
pub const OUTPUT_PLACE_FULL: &str = "output_place_full";
/// Job 1 and tools 20 and 10: `Work` takes one of each, and its guard
/// passes the pair whose tool is ten times the job, the second it is asked.
pub const TWO_ARCS: &str = "two_arcs";
/// Jobs 1 and 2, and `Work` has an auto-concurrency of 2. The net's
/// selector is recorded too.
pub const AUTO_CONCURRENCY_TWO: &str = "auto_concurrency_two";
/// Job 1, and `Work` is timed, due thirty seconds after it became enabled,
/// with a deadline and two tries, its function failing the first: the
/// clock stands at the start. Its timing, deadline, wait between tries and
/// transition function are recorded too.
pub const TIMED: &str = "timed";
/// Job 1; an inhibitor arc on `Alarms`, whose one token its filter
/// refuses; a survey arc on `Notes` with a filter over all its two tokens.
/// Both filters are recorded too.
pub const INHIBITOR_AND_SURVEY: &str = "inhibitor_and_survey";
/// A yard holding one token, a net: the bench with job 1, which `Work`
/// can take. The yard has no transition of its own.
pub const NET_INSIDE: &str = "net_inside";

/// What a transition function that is held calls, with its transition's
/// name: where a test holds it, at a gate.
pub type Hold = Arc<dyn Fn(&'static str) + Send + Sync>;

/// The instant every net's clock starts at, and stands at until a test
/// moves it: 2027-01-15T08:00:00Z.
pub fn nine() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000)
}

/// `instant` as the seconds since [`nine`]: `+30s`.
fn since_nine(instant: SystemTime) -> String {
    match instant.duration_since(nine()) {
        Ok(after) => format!("+{}s", after.as_secs()),
        Err(_) => "before".to_owned(),
    }
}

/// How a bench is built: what its tokens are, what its guard refuses, and
/// which of its functions beyond key, filter, guard and priority record
/// their calls.
#[derive(Debug, Clone, Default)]
struct Shape {
    /// Whether `Work` declares that it reads external state.
    external: bool,
    jobs: Vec<u32>,
    guard_refuses: Vec<u32>,
    done_full: bool,
    auto_concurrency: u32,
    /// Whether `Look` is there, to read a job.
    reader: bool,
    /// Whether the transition function and its placement function record.
    records_function: bool,
    /// Whether the net has a selector, which records.
    records_selector: bool,
    /// Whether `Work` is timed, with a deadline and two tries, its function
    /// failing the first: timing, deadline, wait and function record.
    on_the_clock: bool,
}

/// The net of `situation`, as built; `external` says whether `Work`
/// declares that it reads external state. Each recorded function writes
/// its call to `calls`. `Work`'s function is inline, so every call is made
/// on the thread that asks; `Look`'s runs on a thread of its own and calls
/// `hold`. The net does not check what it keeps, whatever the features:
/// the check calls the functions too.
///
/// # Panics
///
/// For a name that is not in [`SITUATIONS`].
pub fn net_of(situation: &str, external: bool, calls: &Calls, hold: &Hold) -> Net {
    let mut shape = Shape {
        external,
        jobs: vec![1],
        auto_concurrency: 1,
        ..Shape::default()
    };
    match situation {
        CAN_LAUNCH => {
            shape.jobs = vec![1, 2];
            shape.records_function = true;
        }
        SECOND_TOKEN_ACCEPTED => {
            shape.jobs = vec![1, 2];
            shape.guard_refuses = vec![1];
        }
        GUARD_SAYS_NO => shape.guard_refuses = vec![1],
        TOKEN_IN_USE => shape.reader = true,
        OUTPUT_PLACE_FULL => shape.done_full = true,
        TWO_ARCS => return bench_of_two_arcs(&shape, calls),
        AUTO_CONCURRENCY_TWO => {
            shape.jobs = vec![1, 2];
            shape.auto_concurrency = 2;
            shape.records_selector = true;
        }
        TIMED => shape.on_the_clock = true,
        INHIBITOR_AND_SURVEY => return bench_with_inhibitor_and_survey(&shape, calls),
        NET_INSIDE => {
            let mut b = NetBuilder::new();
            b.clock(Clock::simulated(nine()));
            let yard = b.place_nested::<Net>("Yard");
            b.seed(yard, [bench(&shape, calls, hold)]);
            return built(b);
        }
        other => panic!("no situation is named {other:?}"),
    }
    bench(&shape, calls, hold)
}

/// What a try of `Work` that fails fails with.
#[derive(Debug)]
struct FirstTry;

impl fmt::Display for FirstTry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the first try of a job fails")
    }
}

impl std::error::Error for FirstTry {}

/// The places of a bench: `Jobs`, a port with the key `number`, holding
/// the shape's jobs, and `Done`, with the key `number`, of capacity 1 and
/// holding a token where the shape says it is full; the net's clock; and
/// its selector, where it has one.
fn bench_places(
    b: &mut NetBuilder,
    shape: &Shape,
    calls: &Calls,
) -> (PlaceRef<u32>, PlaceRef<u32>) {
    b.clock(Clock::simulated(nine()));
    let jobs = b.place::<u32>("Jobs");
    let done = b.place::<u32>("Done");
    b.port(jobs);
    let record = calls.clone();
    b.key(jobs, "number", move |job: &u32| {
        record.record("key", format!("Jobs:{job}"));
        i64::from(*job)
    });
    let record = calls.clone();
    b.key(done, "number", move |made: &u32| {
        record.record("key", format!("Done:{made}"));
        i64::from(*made)
    });
    if shape.done_full {
        b.capacity(done, 1);
        b.seed(done, [0]);
    }
    b.seed(jobs, shape.jobs.clone());
    if shape.records_selector {
        let record = calls.clone();
        b.selector(Selector::function(
            "choose",
            (),
            move |offered: &[Offered]| {
                let names: Vec<&str> = offered.iter().map(|each| each.name).collect();
                record.record("selector", names.join(","));
                offered.first().map(|each| each.transition)
            },
        ));
    }
    (jobs, done)
}

/// `Work`'s arc on `Jobs`: it takes one job its filter `wanted` accepts,
/// which is every job.
fn job_arc(jobs: PlaceRef<u32>, calls: &Calls) -> TakeArc<u32> {
    let record = calls.clone();
    TakeArc::new(jobs).filter(Filter::function("wanted", move |job: &u32| {
        record.record("filter", job);
        true
    }))
}

/// `Work`'s priority function `urgency`, asked of the job, which answers 0.
fn urgency(calls: &Calls) -> Priority {
    let record = calls.clone();
    Priority::function("urgency", ("job",), move |job: &u32| {
        record.record("priority", job);
        0.0
    })
}

/// What `Work` declares beside its arcs and its function: its guard
/// `ready`, which refuses the jobs the shape says, its priority, that it
/// is inline, and as the shape says that it reads external state, its
/// auto-concurrency, and its timing, deadline and two tries with a wait.
fn work_options(work: &mut TransitionBuilder<'_>, shape: &Shape, calls: &Calls) {
    let (record, refuses) = (calls.clone(), shape.guard_refuses.clone());
    work.guard(Guard::function("ready", ("job",), move |job: &u32| {
        record.record("guard", job);
        !refuses.contains(job)
    }));
    work.priority(urgency(calls));
    work.inline();
    work.auto_concurrency(shape.auto_concurrency);
    if shape.external {
        work.reads_external_state(ExternalState::new().what("the record of calls"));
    }
    if shape.on_the_clock {
        let record = calls.clone();
        work.timing(Timing::function("when", (), move |start: SystemTime| {
            record.record("timing", since_nine(start));
            start.checked_add(Duration::from_secs(30))
        }));
        let record = calls.clone();
        work.net_time_deadline(Timing::function("by", (), move |launch: SystemTime| {
            record.record("deadline", since_nine(launch));
            launch.checked_add(Duration::from_secs(600))
        }));
        let record = calls.clone();
        work.tries(2).wait_between_tries(Timing::wait_function(
            "pause",
            (),
            move |found: SystemTime, try_number: u32| {
                record.record("wait", format!("{},try{try_number}", since_nine(found)));
                found.checked_add(Duration::from_secs(1))
            },
        ));
    }
}

/// The bench: `Jobs -Work-> Done`. `Work` takes one job its filter accepts
/// and its guard passes, is ranked by its priority function, and puts ten
/// times the job in `Done`: through a placement function `put` where the
/// shape records the function, failing the first try of each job where it
/// is on the clock. With a reader, `Look` takes from `Looks` and reads a
/// job, its function held and not recorded.
fn bench(shape: &Shape, calls: &Calls, hold: &Hold) -> Net {
    let mut b = NetBuilder::new();
    let (jobs, done) = bench_places(&mut b, shape, calls);
    let arc = job_arc(jobs, calls).named("job");
    let mut work = if shape.records_function {
        let done_arc = done.named("done");
        let to_done = done_arc.arc_ref();
        let (record, placed) = (calls.clone(), calls.clone());
        b.transition(
            "Work",
            (arc,),
            (done_arc,),
            (move |job: Lent<u32>| {
                record.record("function", *job);
                *job * 10
            })
            .placement_function("put", move |made: u32| {
                placed.record("placement", made);
                Placement::new().along(&to_done, made)
            }),
        )
    } else if shape.on_the_clock {
        let record = calls.clone();
        // The jobs tried so far: what tells a first try from a second.
        let tried: Mutex<Vec<u32>> = Mutex::new(Vec::new());
        b.transition(
            "Work",
            (arc,),
            (done.named("done"),),
            move |job: Lent<u32>| -> Result<(u32,), FirstTry> {
                record.record("function", *job);
                let mut tried = tried.lock().unwrap_or_else(PoisonError::into_inner);
                if tried.contains(&*job) {
                    Ok((*job * 10,))
                } else {
                    tried.push(*job);
                    Err(FirstTry)
                }
            },
        )
    } else {
        b.transition("Work", (arc,), (done.named("done"),), |job: Lent<u32>| {
            (*job * 10,)
        })
    };
    work_options(&mut work, shape, calls);
    if shape.reader {
        let looks = b.place::<()>("Looks");
        b.seed(looks, [()]);
        let held = Arc::clone(hold);
        b.transition(
            "Look",
            (
                TakeArc::new(looks).named("look"),
                ReadArc::new(jobs).named("job"),
            ),
            (),
            move |_: Lent<()>, _: &u32| held("Look"),
        );
    }
    built(b)
}

/// The bench, `Work` taking a job and a tool: `Tools` holds 20 and 10,
/// and the guard `fits`, asked of the pair, passes the tool that is ten
/// times the job.
fn bench_of_two_arcs(shape: &Shape, calls: &Calls) -> Net {
    let mut b = NetBuilder::new();
    let (jobs, done) = bench_places(&mut b, shape, calls);
    let tools = b.place::<u32>("Tools");
    b.seed(tools, [20, 10]);
    let mut work = b.transition(
        "Work",
        (
            job_arc(jobs, calls).named("job"),
            TakeArc::new(tools).named("tool"),
        ),
        (done.named("done"),),
        |job: Lent<u32>, _: Lent<u32>| (*job * 10,),
    );
    let record = calls.clone();
    work.guard(Guard::function(
        "fits",
        ("job", "tool"),
        move |job: &u32, tool: &u32| {
            record.record("guard", format!("{job},{tool}"));
            *tool == *job * 10
        },
    ));
    work.priority(urgency(calls));
    work.inline();
    built(b)
}

/// The bench, `Work` with two more arcs: an inhibitor arc on `Alarms`,
/// whose filter `alarming` refuses the one token there, and a survey arc
/// on `Notes`, whose filter over all, `noted`, keeps both its tokens.
fn bench_with_inhibitor_and_survey(shape: &Shape, calls: &Calls) -> Net {
    let mut b = NetBuilder::new();
    let (jobs, done) = bench_places(&mut b, shape, calls);
    let alarms = b.place::<u32>("Alarms");
    let notes = b.place::<u32>("Notes");
    b.seed(alarms, [7]);
    b.seed(notes, [4, 5]);
    let record = calls.clone();
    let mut work = b.transition(
        "Work",
        (
            job_arc(jobs, calls).named("job"),
            SurveyArc::new(notes)
                .filter_all("noted", move |notes: &[&u32]| {
                    record.record("filter_over_all", listed(notes));
                    notes.to_vec()
                })
                .named("notes"),
        ),
        (done.named("done"),),
        |job: Lent<u32>, _: Vec<&u32>| (*job * 10,),
    );
    let record = calls.clone();
    work.inhibitor(
        InhibitorArc::new(alarms)
            .filter(Filter::function("alarming", move |alarm: &u32| {
                record.record("inhibitor_filter", alarm);
                false
            }))
            .named("no_alarm"),
    );
    work_options(&mut work, shape, calls);
    built(b)
}

/// `tokens` written `4,5`.
fn listed(tokens: &[&u32]) -> String {
    let written: Vec<String> = tokens.iter().map(|token| token.to_string()).collect();
    written.join(",")
}

/// The net `b` builds, not checking what it keeps.
fn built(b: NetBuilder) -> Net {
    let mut net = b.build().expect("the net of a situation builds");
    net.check_kept_answers(false);
    net
}

// ----- a bench whose function fails -------------------------------------------

/// What fails in a [`failing`] bench: the function of that name panics,
/// saying `the <name> fails`, or, for `"nan"`, the priority function
/// answers `NaN`.
pub const FAILS: [&str; 5] = ["guard", "filter", "priority", "nan", "timing"];

/// The bench `Jobs -Work-> Done` with job 1, `Work` inline: its filter
/// `wanted`, its guard `ready` and its priority `urgency` record their
/// calls, and the one `fails` names fails ([`FAILS`]); for `"timing"`,
/// `Work` is timed by `when`, which records its call and panics. `external`
/// says whether `Work` declares that it reads external state.
pub fn failing(fails: &'static str, external: bool, calls: &Calls) -> Net {
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(nine()));
    let jobs = b.place::<u32>("Jobs");
    let done = b.place::<u32>("Done");
    b.seed(jobs, [1]);
    let record = calls.clone();
    let arc = TakeArc::new(jobs)
        .filter(Filter::function("wanted", move |job: &u32| {
            record.record("filter", job);
            assert!(fails != "filter", "the filter fails");
            true
        }))
        .named("job");
    let mut work = b.transition("Work", (arc,), (done.named("done"),), |job: Lent<u32>| {
        (*job * 10,)
    });
    let record = calls.clone();
    work.guard(Guard::function("ready", ("job",), move |job: &u32| {
        record.record("guard", job);
        assert!(fails != "guard", "the guard fails");
        true
    }));
    let record = calls.clone();
    work.priority(Priority::function("urgency", ("job",), move |job: &u32| {
        record.record("priority", job);
        assert!(fails != "priority", "the priority fails");
        if fails == "nan" { f64::NAN } else { 0.0 }
    }));
    work.inline();
    if external {
        work.reads_external_state(ExternalState::new().what("the record of calls"));
    }
    if fails == "timing" {
        let record = calls.clone();
        work.timing(Timing::function(
            "when",
            (),
            move |start: SystemTime| -> Option<SystemTime> {
                record.record("timing", since_nine(start));
                panic!("the timing fails")
            },
        ));
    }
    built(b)
}

// ----- what a test expects ----------------------------------------------------

/// Compares the calls `made` during one act with those `expected`, in
/// order.
///
/// `expected` is the act in parts, a line each: the calls of the part in
/// the order made, written `guard(1)`, then ` -- ` and a note saying who
/// asks. A call that repeats an earlier call of the act, the same function
/// handed the same arguments, is written with `=` before it, and its
/// part's note says after `again:` why the library asks again: a known
/// shortfall against the rule that one act asks one question once, unless
/// the note says it is by design. A call
/// of a function the act has already asked about other arguments has no
/// mark, and its part's note says after `other:` why asking about another
/// token is justified. A `|` marks where the program's next call begins,
/// and is neither a repeat nor another token.
///
/// # Panics
///
/// Where the calls differ, writing those made as `expected` would write
/// them; where a `=` is missing or stands before a call that repeats
/// nothing; and where a note lacks its `again:` or its `other:`, or has
/// one it has no call for.
pub fn check(act: &str, made: &[Call], expected: &str) {
    let mut wrong: Vec<String> = Vec::new();
    let mut asked: Vec<Call> = Vec::new();
    for part in expected
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
    {
        let (calls, note) = part.split_once(" -- ").unwrap_or((part, ""));
        let (mut again, mut other) = (false, false);
        for word in calls.split_whitespace() {
            if word == NEXT_CALL {
                asked.push(Call {
                    function: NEXT_CALL,
                    arguments: String::new(),
                });
                continue;
            }
            let written = word.trim_start_matches('=');
            let call = written
                .strip_suffix(')')
                .and_then(|call| call.split_once('('))
                .and_then(|(function, arguments)| {
                    let function = FUNCTIONS.iter().find(|known| **known == function)?;
                    Some(Call {
                        function,
                        arguments: arguments.to_owned(),
                    })
                });
            let Some(call) = call else {
                wrong.push(format!("{word:?} is not a call of a function recorded"));
                continue;
            };
            let repeats = asked.contains(&call);
            if word.starts_with('=') != repeats {
                wrong.push(if repeats {
                    format!("{call} repeats an earlier call and is not marked `=`")
                } else {
                    format!("{call} is marked `=` and repeats no earlier call")
                });
            }
            again |= repeats;
            other |= !repeats
                && asked
                    .iter()
                    .any(|earlier| earlier.function == call.function);
            asked.push(call);
        }
        if again != note.contains("again:") {
            wrong.push(format!(
                "the part {calls:?} says `again:` and why where a call repeats, and only there"
            ));
        }
        if other != note.contains("other:") {
            wrong.push(format!(
                "the part {calls:?} says `other:` and why where a function is asked about \
                 other arguments, and only there"
            ));
        }
    }
    if asked != made {
        wrong.push(format!(
            "the calls made are not those expected:\n    {}",
            written(made)
        ));
    }
    assert!(wrong.is_empty(), "{act}:\n  {}", wrong.join("\n  "));
}

/// The calls of one act that repeat an earlier call of their piece of
/// work with the same arguments: what no act may make. A piece of work
/// ends where a firing's transition function starts or a token made lands,
/// each a change of the net (`function(..)`, and `key(Done:..)` where its
/// piece has not asked it already), so a function asked again after it is
/// asked a new question. The two repeats by design
/// are told apart: the selector is asked once for each launch of a step,
/// so each of its calls counts as the launch it chooses for, its number in
/// the piece; and a transition function's next try begins a piece of its
/// own. Where `Work` reads external state (`external`), the program's next
/// call begins a piece of its own too ([`Calls::next_call`]).
pub fn repeats(calls: &[Call], external: bool) -> Vec<Call> {
    let mut seen: Vec<Call> = Vec::new();
    let mut repeated = Vec::new();
    let mut launches = 0;
    for call in calls {
        if call.is_next_call() {
            if external {
                seen.clear();
                launches = 0;
            }
            continue;
        }
        let lands = call.function == "key" && call.arguments.starts_with("Done:");
        if call.function == "function" || (lands && !seen.contains(call)) {
            seen.clear();
            launches = 0;
        }
        let mut call = call.clone();
        if call.function == "selector" {
            launches += 1;
            call.arguments = format!("{}, launch {launches}", call.arguments);
        }
        if seen.contains(&call) {
            repeated.push(call.clone());
        }
        seen.push(call);
    }
    repeated
}

/// The situations whose `Work` is measured both declaring that it reads
/// external state and not; every other is measured not declaring it.
pub const DECLARED: [&str; 3] = [CAN_LAUNCH, GUARD_SAYS_NO, TOKEN_IN_USE];

/// The functions that record their calls, by the name a call is written
/// with.
pub const FUNCTIONS: [&str; 13] = [
    "key",
    "filter",
    "inhibitor_filter",
    "filter_over_all",
    "guard",
    "bind",
    "priority",
    "selector",
    "timing",
    "deadline",
    "function",
    "wait",
    "placement",
];

/// `calls` as a test writes them: in order, each that repeats an earlier
/// one marked `=`.
pub fn written(calls: &[Call]) -> String {
    let mut text = String::new();
    for (at, call) in calls.iter().enumerate() {
        let repeats = !call.is_next_call() && calls[..at].contains(call);
        let mark = if repeats { "=" } else { "" };
        let _ = write!(text, "{mark}{call} ");
    }
    text.trim_end().to_owned()
}
