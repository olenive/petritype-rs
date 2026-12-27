//! What a viewer is sent as a net arrives inside the loaded net, changed out of its
//! sight: what every net of the arriving token holds the first time, and as one told
//! of before comes back, which nets are to be read again (PROTOCOL.md §7, §12.4;
//! `rules/from-outside.md` 8).

use petritype::{Lent, Net, NetBuilder, NetError, PlaceRef, Reach, Stepping, TakeArc};
use petritype_runner::Host;
use serde_json::Value;

/// Whether the cellar holds an amount or tokens, and stands in the tavern as its
/// subnet or carried by a token.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Case {
    amount: bool,
    carried: bool,
    /// The firings that change it: its own `Tap`, the tavern's `Pour`.
    by: &'static [&'static str],
}

fn cases() -> Vec<Case> {
    let mut cases = Vec::new();
    for amount in [false, true] {
        for carried in [false, true] {
            for by in [&["Tap"][..], &["Pour"], &["Tap", "Pour"]] {
                // No transition function changes an amount in a net it took.
                if !(amount && carried && by.contains(&"Pour")) {
                    let case = Case {
                        amount,
                        carried,
                        by,
                    };
                    cases.push(case);
                }
            }
        }
    }
    cases
}

/// Nine `Jobs`, or 9 in a `Keg`, and `Tap`, which takes 1.
fn cellar(amount: bool) -> Net {
    let mut b = NetBuilder::new();
    b.exposed();
    if amount {
        let keg = b.quantitative_place::<i64>("Keg");
        b.port(keg);
        b.seed_amount(keg, 9);
        b.transition("Tap", (), (), || ())
            .inline()
            .amount_arc(keg.take(1).named("beer"));
    } else {
        let jobs = b.place::<u32>("Jobs");
        b.port(jobs);
        b.seed(jobs, 0..9);
        let job = (TakeArc::new(jobs).named("job"),);
        b.transition("Tap", job, (), |_: Lent<u32>| ()).inline();
    }
    b.build().expect("a cellar")
}

/// A coin in the `Till`, the cellar, and `Pour`, which takes 1 of what it holds.
fn tavern(case: Case) -> Net {
    let mut b = NetBuilder::new();
    b.exposed();
    let till = b.place::<u32>("Till");
    b.seed(till, [7]);
    if case.carried {
        let cellars = b.place_nested::<Net>("Cellar");
        b.stepping(cellars, Stepping::Passive);
        b.seed(cellars, [cellar(case.amount)]);
        if !case.amount {
            let taken = TakeArc::new(cellars).reaching([Reach::new("Jobs").removes(1)]);
            let back = cellars.named("same").passing_on("cellar");
            let taken = (taken.named("cellar"),);
            b.transition("Pour", taken, (back,), |cellar: Lent<Net>| {
                let jobs = cellar.place_ref::<u32>("Jobs").expect("its jobs");
                let (oldest, _) = cellar.tokens(jobs.id()).next().expect("a job");
                cellar.net().remove(jobs, oldest)?;
                Ok::<_, NetError>((cellar.pass_on(),))
            })
            .inline();
        }
    } else {
        let inside = b.subnet_place("Cellar", cellar(case.amount));
        if case.amount {
            let keg = b.quantitative_port_of::<i64>(inside, "Keg");
            b.transition("Pour", (), (), || ())
                .inline()
                .amount_arc(keg.take(1).named("beer"));
        } else {
            let job = (TakeArc::new(b.port_of::<u32>(inside, "Jobs")).named("job"),);
            b.transition("Pour", job, (), |_: Lent<u32>| ()).inline();
        }
    }
    b.build().expect("a tavern")
}

fn fire(net: &mut Net, name: &str) {
    let transition = net.transition_named(name).expect("a transition");
    net.fire(transition).expect("it can launch");
}

fn change(net: &mut Net, case: Case) {
    for name in case.by {
        let cellar = net.place_named("Cellar").expect("its cellar");
        if *name == "Pour" {
            fire(net, name);
        } else if case.carried {
            let (token, _) = net.tokens(cellar).next().expect("a cellar");
            net.nested_scope(cellar, token, |nets| fire(nets[0].1, name))
                .expect("nothing holds it");
        } else {
            net.subnet_scope(cellar, |cellar| fire(cellar, name))
                .expect("nothing holds it");
        }
    }
}

/// A town with a road, served.
fn town() -> (Host, PlaceRef<Net>) {
    let mut b = NetBuilder::new();
    b.exposed();
    let road = b.place_nested::<Net>("Road");
    b.stepping(road, Stepping::Passive);
    let mut host = Host::new("town", b.build().expect("a town"));
    host.set_listening(true);
    (host, road)
}

/// Each `nested` line of the net put on the road: the places on the way down to the net
/// it speaks of, its event's method, and the place it names, `resync` where it says that
/// the net is to be read again.
fn arrives(host: &mut Host, road: PlaceRef<Net>, net: Net) -> Vec<String> {
    let (_, lines) = host.change(|town| town.put(road, net));
    let lines = lines
        .iter()
        .map(|line| serde_json::from_str::<Value>(line).expect("JSON"));
    let nested = lines.filter(|line| line["method"] == "nested");
    nested
        .map(|line| {
            let way = line["params"]["path"].as_array().expect("a path").iter();
            let way: Vec<&str> = way.filter_map(|step| step["place"].as_str()).collect();
            let event = &line["params"]["event"];
            let (method, params) = (event["method"].as_str().unwrap(), &event["params"]);
            let said = ["place", "reason"].map(|name| params[name].as_str());
            let said = said.into_iter().flatten().next().expect("one of them");
            format!("{}: {method} {said}", way.join("/"))
        })
        .collect()
}

#[test]
fn a_viewer_is_sent_what_every_net_of_the_arriving_token_holds() {
    for case in cases() {
        let mut net = tavern(case);
        change(&mut net, case);
        let mut all = vec!["Road: added Till"];
        if case.carried {
            all.push("Road: added Cellar");
        }
        if case.amount {
            all.push("Road/Cellar: amount_added Keg");
        } else {
            all.extend(vec!["Road/Cellar: added Jobs"; 9 - case.by.len()]);
        }
        let (mut host, road) = town();
        assert_eq!(arrives(&mut host, road, net), all, "{case:?}");
    }
}

#[test]
fn a_viewer_is_sent_which_nets_to_read_again_as_a_token_comes_back() {
    for case in cases() {
        let mut net = tavern(case);
        change(&mut net, case);
        let (mut host, road) = town();
        arrives(&mut host, road, net);
        let (net, _) = host.change(|town| town.take(road, 1).pop());
        let mut net = net.expect("on the road");
        change(&mut net, case);
        assert_eq!(
            arrives(&mut host, road, net),
            ["Road: reloaded resync", "Road/Cellar: reloaded resync"],
            "{case:?}"
        );
    }
}
