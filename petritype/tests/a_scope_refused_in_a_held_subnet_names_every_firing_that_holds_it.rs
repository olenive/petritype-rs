//! A scope into a subnet that several firings hold at its ports names each of
//! them by its id and transition, in the order holders are listed, the first
//! to begin first (PROTOCOL.md §12.3), and its error's `also` holds a refusal
//! for each after the first; a write at a port names the first three, in the
//! same order. What such a net waits for names the first of them
//! (`rules/time.md` 20).

use std::time::{Duration, SystemTime};

use petritype::{
    Clock, ClockWaiting, HeldWaiting, HolderState, LaunchWaiting, Lent, Net, NetBuilder, NetError,
    ReadArc, SubnetRef, TakeArc, Timing, Waiting,
};

/// The readers of the cellar's keg, as declared, and as they begin.
const DECLARED: [&str; 4] = ["Pour", "Peek", "Sniff", "Taste"];
const BEGIN: [&str; 4] = ["Peek", "Taste", "Pour", "Sniff"];

/// `Cellar`, whose port `Keg` each of [`DECLARED`] reads, waiting for its
/// launch; on a simulated clock that stands still.
fn tavern() -> (Net, SubnetRef) {
    let mut b = NetBuilder::new();
    let keg = b.place::<u32>("Keg");
    b.port(keg);
    b.seed(keg, [9]);
    let inside = b.build().expect("a cellar");
    let mut b = NetBuilder::new();
    b.exposed();
    b.clock(Clock::simulated(
        SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000),
    ));
    let cellar = b.subnet_place("Cellar", inside);
    let keg = b.port_of::<u32>(cellar, "Keg");
    for name in DECLARED {
        b.transition(name, (ReadArc::new(keg).named("keg"),), (), |_: &u32| ())
            .waits_for_launch()
            .inline();
    }
    (b.build().expect("a tavern"), cellar)
}

fn begin(net: &mut Net, name: &str) {
    let transition = net.transition_named(name).expect("declared");
    net.fire(transition).expect("fires").expect("reserved");
}

fn held(firing: usize, name: &str) -> String {
    format!(
        "the subnet of place \"Cellar\" is held still while firing {firing} of transition \
         {name:?}, which has an arc on one of its ports, is reserved"
    )
}

/// `names` as each began, the first with id 1, told together.
fn told(names: &[&str]) -> String {
    let each = names.iter().enumerate();
    let each: Vec<String> = each.map(|(at, name)| held(at + 1, name)).collect();
    each.join("; also, ")
}

/// Each firing a refusal names, by its id and its transition's name.
fn firings(refused: &NetError) -> Vec<(u64, String)> {
    let NetError::SubnetHeld { also, .. } = refused else {
        panic!("another refusal: {refused}");
    };
    std::iter::once(refused)
        .chain(also.iter())
        .map(|each| match each {
            NetError::SubnetHeld { firing, name, .. } => (firing.get(), name.clone()),
            other => panic!("another reason: {other}"),
        })
        .collect()
}

#[test]
fn a_scope_names_every_firing_and_keeps_each_as_a_refusal_of_its_own() {
    let (mut net, cellar) = tavern();
    for name in BEGIN {
        begin(&mut net, name);
    }
    let refused = net.subnet_scope(cellar.id(), |_| ()).unwrap_err();
    let ids: Vec<(u64, String)> = (1..).zip(BEGIN.map(str::to_owned)).collect();
    assert_eq!(firings(&refused), ids);
    assert_eq!(refused.message_naming(None, None), told(&BEGIN));
    let shown = refused.to_string();
    for name in BEGIN {
        assert_eq!(shown.matches(&format!("{name:?}")).count(), 1, "{shown}");
    }

    // The next is named once the first has ended, and none once all have.
    for (ended, name) in BEGIN.into_iter().enumerate() {
        let refused = net.subnet_scope(cellar.id(), |_| ()).unwrap_err();
        assert_eq!(firings(&refused), ids[ended..]);
        let transition = net.transition_named(name).unwrap();
        net.cancel(transition).expect("cancelled");
    }
    net.subnet_scope(cellar.id(), |_| ()).expect("let go");
}

#[test]
fn a_write_at_the_port_names_the_first_three_in_the_same_order() {
    let (mut net, cellar) = tavern();
    for name in BEGIN {
        begin(&mut net, name);
    }
    let keg = net.port_ref::<u32>(cellar.id(), "Keg").unwrap();
    let refused = net.try_put(keg, 1).unwrap_err();
    let ids: Vec<(u64, String)> = (1..).zip(BEGIN.map(str::to_owned)).collect();
    assert_eq!(firings(&refused), ids);
    assert_eq!(
        refused.message_naming(None, None),
        format!("{}, and 1 more", told(&BEGIN[..3]))
    );
}

/// `Leak` takes the `Keg` of a net, `timed` or not, and is never fired.
fn leaking(timed: Option<Duration>) -> NetBuilder {
    let mut b = NetBuilder::new();
    b.exposed();
    let keg = b.place::<u32>("Keg");
    b.port(keg);
    b.seed(keg, [9]);
    let mut leak = b.transition(
        "Leak",
        (TakeArc::new(keg).named("keg"),),
        (),
        |_: Lent<u32>| (),
    );
    leak.inline();
    if let Some(after) = timed {
        leak.timing(Timing::after(after));
    }
    b
}

/// `names`, declared in that order, each reading the keg of `inside`, at
/// `Cellar`, and waiting for its launch.
fn reading(inside: Net, names: &[&'static str]) -> NetBuilder {
    let mut b = NetBuilder::new();
    b.exposed();
    let cellar = b.subnet_place("Cellar", inside);
    let keg = b.port_of::<u32>(cellar, "Keg");
    for name in names {
        b.transition(*name, (ReadArc::new(keg).named("keg"),), (), |_: &u32| ())
            .waits_for_launch()
            .inline();
    }
    b
}

/// The subnet of `net` at `Cellar`.
fn cellar_of(net: &Net) -> &Net {
    let place = net.place_named("Cellar").expect("declared");
    net.subnet(place).expect("a subnet")
}

/// `Pour` is declared first and `Peek` took hold first: `Peek` is named, until
/// it ends, and then the next that took hold.
#[test]
fn what_it_waits_for_names_the_firing_that_took_hold_first() {
    let mut net = reading(leaking(None).build().unwrap(), &DECLARED)
        .build()
        .expect("a tavern");
    for name in BEGIN {
        begin(&mut net, name);
    }
    for (id, name) in (1..).zip(BEGIN) {
        let (waiting, _) = net.waiting_inside(cellar_of(&net)).expect("held");
        let Waiting::Held(HeldWaiting { holder, words, .. }) = &waiting else {
            panic!("another answer: {waiting:?}");
        };
        assert_eq!(
            (holder.firing.get(), &*holder.name, holder.state),
            (id, name, HolderState::Reserved)
        );
        assert!(
            words.contains(&format!(
                "held by firing {id} of transition {name:?} of net"
            )),
            "{words}"
        );
        let transition = net.transition_named(name).unwrap();
        net.cancel(transition).expect("cancelled");
    }
    assert!(net.waiting_inside(cellar_of(&net)).is_none(), "let go");
}

/// `Leak`, of the cellar, comes due while the cellar is held.
#[test]
fn what_is_due_in_it_names_the_firing_that_took_hold_first() {
    let minute = Duration::from_secs(60);
    let mut b = reading(leaking(Some(minute)).build().unwrap(), &DECLARED);
    b.clock(Clock::simulated(SystemTime::UNIX_EPOCH));
    let mut net = b.build().expect("a tavern");
    assert!(net.next_due().is_some(), "notes since when Leak is enabled");
    for name in BEGIN {
        begin(&mut net, name);
    }
    net.advance_by(minute).expect("nothing is due before");
    let waiting = net.waiting().expect("something is due");
    let Waiting::Launch(LaunchWaiting {
        clock: Some(ClockWaiting { name, holder, .. }),
        ..
    }) = waiting
    else {
        panic!("another answer: {waiting:?}");
    };
    assert_eq!(name, "Leak");
    let holder = holder.expect("the cellar is held");
    assert_eq!((holder.firing.get(), &*holder.name), (1, "Peek"));
}

/// The innermost cellar is held at its own port by `Listen` of the net around
/// it, and through that net by `Pour` of the outermost. The first to take hold
/// is named; at one instant, that of the outer net.
#[test]
fn of_holders_in_two_nets_the_first_to_take_hold_is_named() {
    for (apart, named) in [(true, "Listen"), (false, "Pour")] {
        let inner = leaking(None).build().unwrap();
        let mut around = reading(inner, &["Listen"]);
        let keg = around.place::<u32>("Keg");
        around.port(keg);
        around.seed(keg, [1]);
        let mut b = reading(around.build().unwrap(), &["Pour"]);
        b.clock(Clock::simulated(SystemTime::UNIX_EPOCH));
        let mut net = b.build().unwrap();
        let cellar = net.place_named("Cellar").unwrap();
        net.subnet_scope(cellar, |inside| begin(inside, "Listen"))
            .expect("not held yet");
        if apart {
            net.advance_by(Duration::from_secs(1)).expect("nothing due");
        }
        begin(&mut net, "Pour");
        let asked = cellar_of(cellar_of(&net));
        let (waiting, _) = net.waiting_inside(asked).expect("held");
        let Waiting::Held(HeldWaiting { holder, .. }) = &waiting else {
            panic!("another answer: {waiting:?}");
        };
        assert_eq!(holder.name, named, "apart: {apart}");
    }
}
