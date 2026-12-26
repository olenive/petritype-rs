//! While a sequential run waits for its own firing, the return of a
//! function in a net inside, at any depth, a passive place's included, wakes
//! it, and that firing lands then, as in a run's round (`rules/firing.md`
//! 4), rather than once the run's own firing has ended. No test sleeps:
//! each function waits at a gate, which a landing opens.

use std::sync::{Arc, Mutex};

use petritype::drivers::{self, Limits, Mode};
use petritype::{Event, Lent, Net, NetBuilder, Stepping, TakeArc};

use crate::support;
use support::gate::{Gate, patiently};

/// `name`, on a thread, at `gate`, once it has opened `opens` where given.
fn at(b: &mut NetBuilder, name: &str, gate: &Gate, opens: Option<&Gate>) {
    let from = b.place::<u32>(format!("In {name}"));
    b.seed(from, [1]);
    let (gate, opens) = (gate.clone(), opens.cloned());
    b.transition(
        name,
        (TakeArc::new(from).named("x"),),
        (),
        move |_: Lent<u32>| {
            if let Some(opens) = &opens {
                opens.open();
            }
            gate.pass();
        },
    );
}

/// `First` and `Second`, each in a subnet of a net of its own, launched by
/// the program. `Mix`, the run's own, lets `Second` return; its landing lets
/// `First`, whose net a look comes to before `Second`'s, return, too late
/// for that look; and `First`'s landing lets `Mix`. So the run lands both
/// only where the return of each wakes it.
#[test]
fn a_function_inside_that_returns_wakes_the_run_that_waits_for_its_own_firing() {
    for passive in [false, true] {
        let [first, second, mix] = [(); 3].map(|()| Gate::new());
        let mut b = NetBuilder::new();
        b.exposed();
        for (name, gate) in [("First", &first), ("Second", &second)] {
            let mut inner = NetBuilder::new();
            inner.exposed();
            at(&mut inner, name, gate, None);
            let mut middle = NetBuilder::new();
            middle.exposed();
            middle.subnet_place("Inner", inner.build().unwrap());
            let seat = b.subnet_place(format!("Shed {name}"), middle.build().unwrap());
            if passive {
                b.stepping(seat, Stepping::Passive);
            } else {
                b.stepping(seat, Stepping::OuterFirst);
            }
        }
        at(&mut b, "Mix", &mix, Some(&second));
        let mut net = b.build().unwrap();
        for name in ["First", "Second"] {
            let seat = net.place_named(&format!("Shed {name}")).unwrap();
            net.subnet_scope(seat, |middle| {
                let inner = middle.place_named("Inner").unwrap();
                middle.subnet_scope(inner, |inner| {
                    let named = inner.transition_named(name).unwrap();
                    inner.fire(named).unwrap().expect("named");
                })
            })
            .unwrap()
            .unwrap();
        }
        let landed: Arc<Mutex<Vec<String>>> = Arc::default();
        let told = Arc::clone(&landed);
        net.observe(move |event: &Event, _, net: &Net| {
            let Event::Landed { transition, .. } = event else {
                return;
            };
            let (_, info) = net.transitions().find(|(id, _)| id == transition).unwrap();
            told.lock().unwrap().push(info.name.to_owned());
            match info.name {
                "Second" => first.open(),
                "First" => mix.open(),
                _ => {}
            }
        });
        let summary = patiently("the run", &mut net, |net| {
            drivers::run(net, Mode::Sequential, Limits::default())
        })
        .unwrap();
        assert!(summary.quiesced, "passive {passive}");
        assert_eq!(summary.counts.landed, 3, "passive {passive}");
        let landed = landed.lock().unwrap();
        assert_eq!(*landed, ["Second", "First", "Mix"], "passive {passive}");
    }
}
