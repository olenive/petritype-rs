//! A runner binary whose transition functions take their time: what the
//! heartbeat says while one runs.
//!
//! ```text
//! PETRITYPE_RUNNER_HEARTBEAT_MS=100 cargo run -p petritype-runner --example slow_functions
//! {"id":"1","method":"load","params":{"net":"slow-office","params":{"ms":500}}}
//! {"id":"2","method":"step","params":{}}
//! {"id":"3","method":"step","params":{}}
//! {"id":"4","method":"shutdown","params":{}}
//! ```
//!
//! It carries one net, `slow-office`: a clerk at the `Desk`, a net the
//! desk's one token carries, who files `jobs` letters one at a time, and
//! out in the office a `Tally`, which moves `tallies` receipts one at a
//! time to `Tallied` and reads the office's `Stamp` as it does. Every
//! transition function sleeps `ms` milliseconds. `File` runs inline, on the
//! owner's thread, inside the deep step, so while it runs the process
//! answers no request; `Tally` runs on a thread of its own, as every
//! function of the loaded net does, one that reads included, so reads are
//! answered meanwhile. The heartbeat names the function that runs: `File`
//! with the clerk's `path` and `nested_id`, `Tally` with neither. The desk
//! is inner first, so the clerk files every letter before the first tally.
//! `Tally` prints a line for each receipt, which the runner sends to
//! stderr, never into the protocol on stdout. The runner's tests over real
//! pipes start this binary.

use std::process::ExitCode;
use std::thread;
use std::time::Duration;

use petritype::{Lent, Net, NetBuilder, ReadArc, TakeArc};
use petritype_runner::{LoadError, NetEntry, ParamSpec};
use serde::Deserialize;

/// `load {params}` for `slow-office`.
#[derive(Debug, Deserialize)]
struct Office {
    /// How long every transition function takes, in milliseconds.
    ms: u64,
    /// How many letters the clerk files.
    jobs: u32,
    /// How many receipts the tally moves.
    tallies: u32,
}

/// The clerk's net, `Letters -File-> Filed`, with `jobs` letters to file.
fn clerk(jobs: u32, pause: Duration) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    let letters = b.place::<u32>("Letters");
    let filed = b.place::<u32>("Filed");
    b.seed(letters, 0..jobs);
    b.transition(
        "File",
        (TakeArc::new(letters).named("letters"),),
        (filed.named("filed").passing_on("letters"),),
        move |n: Lent<u32>| {
            thread::sleep(pause);
            (n.pass_on(),)
        },
    );
    Ok(b.build()?)
}

/// The office: the clerk on the `Desk`, and `Receipts -Tally-> Tallied`,
/// which reads the `Stamp` as it moves each receipt.
fn slow_office(office: Office) -> Result<Net, LoadError> {
    let pause = Duration::from_millis(office.ms);
    let mut b = NetBuilder::new();
    let desk = b.place_nested::<Net>("Desk");
    let receipts = b.place::<u32>("Receipts");
    let tallied = b.place::<u32>("Tallied");
    let stamp = b.place::<String>("Stamp");
    b.seed(desk, [clerk(office.jobs, pause)?]);
    b.seed(receipts, 0..office.tallies);
    b.seed(stamp, ["Tallied".to_owned()]);
    b.transition(
        "Tally",
        (
            TakeArc::new(receipts).named("receipts"),
            ReadArc::new(stamp).named("stamp"),
        ),
        (tallied.named("tallied").passing_on("receipts"),),
        move |receipt: Lent<u32>, _: &String| {
            thread::sleep(pause);
            println!("tallying receipt {}", *receipt);
            (receipt.pass_on(),)
        },
    );
    Ok(b.build()?)
}

fn main() -> ExitCode {
    petritype_runner::main([NetEntry::typed("slow-office", slow_office)
        .description("A clerk files letters and a tally counts receipts, each taking a while")
        .param(ParamSpec::new("ms", "u64").default(300))
        .param(ParamSpec::new("jobs", "u32").default(2))
        .param(ParamSpec::new("tallies", "u32").default(1))])
}
