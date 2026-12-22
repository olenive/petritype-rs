//! An async function whose executor lets go of its task past its firing's
//! real-time limit is told `timed_out` (PROTOCOL.md §7.1), the letting go
//! after it, then the `switched` of a transition its failure switches off,
//! and the started net goes on; let go of before the limit it is told
//! `cancelled`, and the net stops, however late the runner looks. The
//! source of real time is moved by hand.

use std::sync::{Arc, Mutex};
use std::time::{Duration, UNIX_EPOCH};

use petritype::{Clock, FiringTask, Loan, ManualTime, Net, NetBuilder, Spawner, TakeArc};
use petritype_runner::protocol::Request;
use petritype_runner::{Input, LoadError, NetEntry, Outgoing, Owner, Params};
use serde_json::{Value, json};

#[path = "common/gate.rs"]
#[allow(dead_code)]
mod gate;

use gate::{Wakes, settle};

const LET_GO: &str =
    "the executor of its async function let go of its task before the function returned";

fn lines(outgoing: Vec<Outgoing>) -> Vec<Value> {
    outgoing
        .into_iter()
        .filter_map(|outgoing| match outgoing {
            Outgoing::Line(line) => Some(serde_json::from_str(&line).unwrap()),
            Outgoing::Exit => None,
        })
        .collect()
}

#[test]
fn past_its_limit_it_is_told_timed_out_and_before_it_cancelled() {
    for late in [true, false] {
        let hand = ManualTime::new(UNIX_EPOCH);
        let source = hand.clone();
        let entry = NetEntry::new("site", move |_: &Params| -> Result<Net, LoadError> {
            let mut b = NetBuilder::new();
            b.clock(Clock::real().source(source.clone()));
            let pages = b.place::<u32>("Pages");
            b.seed(pages, [7]);
            b.transition_async(
                "Fetch",
                (TakeArc::new(pages).named("page"),),
                (),
                |page: Loan<u32>| async move {
                    let _page = page;
                    std::future::pending::<()>().await;
                },
            )
            .real_time_limit(Duration::from_secs(5))
            .switched_off_when_failed(true);
            Ok(b.build()?)
        });
        let mut owner = Owner::new(vec![entry], Default::default(), Duration::from_secs(30));
        let wakes = Wakes::of(&mut owner);
        let tasks: Arc<Mutex<Vec<FiringTask>>> = Arc::default();
        let keeps = Arc::clone(&tasks);
        owner.set_spawner(Spawner::on_own_threads(move |task| {
            keeps.lock().unwrap().push(task);
            Ok(())
        }));
        for (id, method, params) in [
            ("1", "load", json!({"net": "site"})),
            ("2", "start", json!({})),
        ] {
            let request = Input::Request(Request {
                id: id.into(),
                method: method.into(),
                params,
            });
            lines(settle(&mut owner, &wakes, request, false));
        }
        assert_eq!(
            tasks.lock().unwrap().len(),
            1,
            "late {late}: Fetch launched"
        );

        if late {
            hand.move_on(Duration::from_secs(6));
        }
        tasks.lock().unwrap().clear();
        if !late {
            hand.move_on(Duration::from_secs(6));
        }
        wakes.take(1);
        let told = lines(settle(&mut owner, &wakes, Input::Returned, false));

        let methods: Vec<&str> = told
            .iter()
            .map(|line| line["method"].as_str().unwrap())
            .filter(|method| *method != "enabled")
            .collect();
        let failed = &told[0]["params"];
        if late {
            assert_eq!(methods, ["failed", "switched", "execution_stopped"]);
            assert_eq!(failed["kind"], "timed_out");
            assert_eq!(
                failed["error"],
                format!(
                    "firing 1 of transition \"Fetch\" ran out of its real_time_limit of 5 s: it \
                     failed late; then its transition function failed: {LET_GO}"
                )
            );
            assert_eq!(told[1]["params"]["transition"], "Fetch");
            let stop = &told.last().unwrap()["params"];
            assert_eq!(stop["reason"], "no_enabled_transitions", "the net went on");
        } else {
            assert_eq!(methods, ["failed", "execution_stopped"]);
            assert_eq!(failed["kind"], "cancelled");
            assert_eq!(failed["error"], LET_GO);
            let stop = &told.last().unwrap()["params"];
            assert_eq!(stop["reason"], "transition_failed");
            assert_eq!(stop["message"], LET_GO);
        }
    }
}
