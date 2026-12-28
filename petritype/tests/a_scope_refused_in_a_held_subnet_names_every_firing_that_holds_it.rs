//! A scope into a subnet that several firings hold at its ports names each of
//! them by its id and transition, in the order holders are listed, the first
//! to begin first (PROTOCOL.md §12.3), and its error's `also` holds a refusal
//! for each after the first; a write at a port names the first three, in the
//! same order.

use std::time::{Duration, SystemTime};

use petritype::{Clock, Net, NetBuilder, NetError, ReadArc, SubnetRef};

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
