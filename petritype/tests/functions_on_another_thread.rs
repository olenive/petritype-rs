//! A transition function runs on another thread unless its transition is
//! declared inline, in every way of firing where a function runs: `fire`,
//! `step`, a press, an unnamed `fire` that fires inside a net, and the
//! drivers. The definition says which. (This crate's unit tests run a
//! function by hand, in `src/firing/launch.rs`.)

use std::sync::{Arc, Mutex};
use std::thread::{self, ThreadId};

use petritype::control::{Control, Pressed, Value};
use petritype::drivers::{self, Limits, Mode};
use petritype::{Firing, Lent, Net, NetBuilder, PlaceRef, Runs, TakeArc, TransitionId};

/// Where each transition function ran, in the order they ran.
type Seen = Arc<Mutex<Vec<ThreadId>>>;

/// `Inbox -Work-> Out`, with `tokens` in the inbox, inline or not, its
/// transition function writing down the thread it ran on; and a control
/// `work` that fires it.
fn worker(tokens: u32, inline: bool) -> (Net, TransitionId, PlaceRef<u32>, Seen) {
    let seen = Seen::default();
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.seed(inbox, 0..tokens);
    let saw = Arc::clone(&seen);
    let mut work = b.transition(
        "Work",
        (TakeArc::new(inbox).named("inbox"),),
        (out.named("out").passing_on("inbox"),),
        move |n: Lent<u32>| {
            saw.lock().unwrap().push(thread::current().id());
            (n.pass_on(),)
        },
    );
    if inline {
        work.inline();
    }
    let id = work.id();
    b.control(Control::fire("work", "Work", id));
    (b.build().expect("one transition"), id, out, seen)
}

/// Fires `transition` and waits for it to land.
fn fire_landed(net: &mut Net, transition: TransitionId) {
    let firing = net.fire(transition).unwrap().expect("named");
    landed(net, &[firing]);
}

/// Waits for `firings`, each of which lands.
fn landed(net: &mut Net, firings: &[Firing]) {
    let outcomes = net.wait(firings).unwrap();
    assert!(
        outcomes.iter().all(petritype::Waited::landed),
        "{outcomes:?}"
    );
}

/// Presses the fire control `control` and waits for its firing to land.
fn press_landed(net: &mut Net, control: &str) {
    let Pressed::Fired(firing) = net.press(control, Value::None).unwrap() else {
        panic!("a fire control fires");
    };
    landed(net, &[firing]);
}

/// Every transition function of `seen` ran on the caller's thread, or none
/// did.
fn ran_here(seen: &Seen, count: usize) -> bool {
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), count, "every function ran");
    let here = thread::current().id();
    assert!(
        seen.iter().all(|id| *id == here) || seen.iter().all(|id| *id != here),
        "all here or none: {seen:?}"
    );
    seen.iter().all(|id| *id == here)
}

#[test]
fn fire_step_and_press_run_a_transition_function_on_another_thread_unless_inline() {
    for inline in [false, true] {
        let (mut net, work, out, seen) = worker(3, inline);
        fire_landed(&mut net, work);
        let stepped = net.step().unwrap();
        assert_eq!(stepped.len(), 1);
        landed(&mut net, &stepped);
        press_landed(&mut net, "work");
        assert_eq!(net.count(out.id()), 3, "each landed");
        assert_eq!(ran_here(&seen, 3), inline, "inline {inline}");
    }
}

/// An unnamed `fire` whose turn falls to a net inside runs the inner
/// transition function as that net would, and lands it within the call.
#[test]
fn an_unnamed_fire_runs_an_inner_transition_function_on_another_thread_unless_inline() {
    for inline in [false, true] {
        let (inner, _, inner_out, seen) = worker(3, inline);
        let mut b = NetBuilder::new();
        let desk = b.place_nested::<Net>("Desk");
        b.seed(desk, [inner]);
        let mut net = b.build().unwrap();

        for _ in 0..3 {
            let firing = net.fire(None).unwrap().expect("one fires inside");
            assert_eq!(firing.path().len(), 1, "inside");
            assert!(
                firing.outcome().is_some_and(petritype::Outcome::landed),
                "landed within the call"
            );
        }
        let (token, _) = net.tokens(desk.id()).next().unwrap();
        let landed = net.nested(desk.id(), token).unwrap()[0]
            .1
            .count(inner_out.id());
        assert_eq!(landed, 3);
        assert_eq!(ran_here(&seen, 3), inline, "inline {inline}");
    }
}

#[test]
fn the_sequential_driver_runs_a_transition_function_on_another_thread_unless_inline() {
    for inline in [false, true] {
        let (mut net, _, out, seen) = worker(3, inline);
        let summary = drivers::run(&mut net, Mode::Sequential, Limits::default()).unwrap();
        assert_eq!(summary.counts.landed, 3);
        assert_eq!(net.count(out.id()), 3);
        assert_eq!(ran_here(&seen, 3), inline, "inline {inline}");
    }
}

/// The concurrent driver runs an inline transition function on its own
/// thread as it launches, and any other on its workers.
#[test]
fn the_concurrent_driver_runs_an_inline_transition_function_on_its_own_thread() {
    for inline in [false, true] {
        let (mut net, _, out, seen) = worker(3, inline);
        let summary = drivers::run(&mut net, Mode::Concurrent, Limits::default()).unwrap();
        assert_eq!(summary.counts.landed, 3);
        assert_eq!(net.count(out.id()), 3);
        assert_eq!(ran_here(&seen, 3), inline, "inline {inline}");
    }
}

/// A thread for a transition function, named `kiln`.
fn kiln_thread(work: Box<dyn FnOnce() + Send>) -> std::io::Result<()> {
    thread::Builder::new()
        .name("kiln".into())
        .spawn(work)
        .map(drop)
}

/// No thread for a transition function.
fn no_thread(_: Box<dyn FnOnce() + Send>) -> std::io::Result<()> {
    Err(std::io::Error::other("no threads here"))
}

/// `Inbox -Name-> Out`, with `tokens` in the inbox, `Name` putting out the
/// name of the thread its transition function ran on; and a control `name`
/// that fires it.
fn namer(tokens: u32) -> (Net, TransitionId, PlaceRef<String>) {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<String>("Out");
    b.seed(inbox, 0..tokens);
    let name = b
        .transition(
            "Name",
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out"),),
            |_: Lent<u32>| (thread::current().name().unwrap_or("").to_owned(),),
        )
        .id();
    b.control(Control::fire("name", "Name", name));
    (b.build().expect("one transition"), name, out)
}

/// A net's thread starter starts the thread each transition function that
/// is not inline runs on, in every way of firing that launches in the net.
#[test]
fn a_nets_thread_starter_starts_the_thread_each_transition_function_runs_on() {
    let (mut net, name, out) = namer(4);
    net.set_thread_starter(kiln_thread);
    fire_landed(&mut net, name);
    let stepped = net.step().unwrap();
    landed(&mut net, &stepped);
    press_landed(&mut net, "name");
    let firing = net.fire(None).unwrap().expect("its own choice");
    landed(&mut net, &[firing]);
    assert_eq!(names(&net, out), ["kiln"; 4]);

    let (mut net, name, out) = namer(1);
    fire_landed(&mut net, name);
    assert_eq!(names(&net, out), ["petritype call"], "the library's own");
}

/// The names in `out`.
fn names(net: &Net, out: PlaceRef<String>) -> Vec<String> {
    net.tokens(out.id())
        .map(|(_, name)| name.downcast_ref::<String>().unwrap().clone())
        .collect()
}

/// Where a net's thread starter can start no thread and no transition
/// function of the net is in flight on one, each launch of a function that
/// is not inline is refused before it takes anything: no token moves,
/// nothing is counted and no firing id is spent. An inline function still
/// runs.
#[test]
fn a_thread_starter_that_refuses_refuses_each_launch_before_it_takes_anything() {
    use petritype::drivers::DriverError;
    use petritype::{NetError, PressError};

    let (mut net, work, out, seen) = worker(1, false);
    net.set_thread_starter(no_thread);
    let (counts, next) = (net.counts(), net.next_firing_id());
    assert!(matches!(
        net.fire(work),
        Err(NetError::ThreadUnavailable(_))
    ));
    assert!(matches!(
        net.fire(None),
        Err(NetError::ThreadUnavailable(_))
    ));
    assert!(matches!(net.step(), Err(NetError::ThreadUnavailable(_))));
    assert!(matches!(
        net.press("work", Value::None),
        Err(PressError::Fire(NetError::ThreadUnavailable(_)))
    ));
    assert!(matches!(
        drivers::run(&mut net, Mode::Sequential, Limits::default()),
        Err(DriverError::ThreadUnavailable { .. })
    ));
    assert_eq!(net.count(out.id()), 0);
    assert_eq!((net.counts(), net.next_firing_id()), (counts, next));
    assert!(seen.lock().unwrap().is_empty(), "no function ran");

    // An unnamed fire of a net around it: the inner net's starter refuses.
    let mut b = NetBuilder::new();
    let desk = b.place_nested::<Net>("Desk");
    b.seed(desk, [net]);
    let mut around = b.build().unwrap();
    let Err(NetError::ThreadUnavailable(refused)) = around.fire(None) else {
        panic!("no thread inside");
    };
    assert_eq!((refused.name.as_str(), refused.path.len()), ("Work", 1));
    let (token, inner) = {
        let (token, _) = around.tokens(desk.id()).next().unwrap();
        (token, around.nested(desk.id(), token).unwrap()[0].1.id())
    };
    assert_eq!(
        refused.to_string(),
        format!(
            "transition \"Work\" in net \"{inner:?}\", which token {token} at place \"Desk\" \
             carries, did not launch: no thread could be had for its transition function ({}), so nothing was taken and no firing was recorded; a transition function runs on a thread of its own unless its transition is declared inline",
            refused.reason
        ),
        "the way by name"
    );

    let (mut net, work, out, _) = worker(1, true);
    net.set_thread_starter(no_thread);
    fire_landed(&mut net, work);
    assert_eq!(net.count(out.id()), 1, "an inline function needs no thread");
}

/// A fire refused for want of a thread leaves its token where it was.
#[test]
fn a_fire_refused_for_want_of_a_thread_takes_nothing() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [21]);
    let double = b
        .transition(
            "Double",
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out"),),
            |n: Lent<u32>| (*n * 2,),
        )
        .id();
    let mut net = b.build().unwrap();
    net.set_thread_starter(|_work| Err(std::io::Error::other("no threads here")));
    assert!(matches!(
        net.fire(double),
        Err(petritype::NetError::ThreadUnavailable(_))
    ));
    assert_eq!(net.count(inbox.id()), 1, "nothing taken");
}

#[test]
fn the_definition_says_which_transition_is_inline() {
    let (net, work, _, _) = worker(0, true);
    let (_, info) = net.transitions().next().unwrap();
    assert_eq!(info.runs, Runs::Inline);
    assert_eq!(
        net.topology().transitions[work.index() as usize].runs,
        Runs::Inline
    );
    let (net, _, _, _) = worker(0, false);
    let (_, info) = net.transitions().next().unwrap();
    assert_eq!(info.runs, Runs::Thread, "not inline unless declared");
}
