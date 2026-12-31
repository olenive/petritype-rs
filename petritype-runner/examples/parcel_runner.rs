//! A runner binary: the protocol's conformance nets served over the net
//! protocol.
//!
//! ```text
//! cargo run -p petritype-runner --example parcel_runner -- --describe
//! cargo run -p petritype-runner --example parcel_runner
//! {"id":"1","method":"load","params":{"net":"parcel-distribution"}}
//! {"id":"2","method":"step","params":{}}
//! {"id":"3","method":"get_state","params":{}}
//! {"id":"4","method":"shutdown","params":{}}
//! ```
//!
//! With `--net <name>` it carries that one net alone, so that `describe`
//! lists it only, as a shared transcript of PROTOCOL.md §11 recorded over
//! that net expects; a name it does not carry is refused with the names it
//! does:
//!
//! ```text
//! cargo run -p petritype-runner --example parcel_runner -- --net odd-names --describe
//! cargo run -p petritype-runner --example parcel_runner -- --net workshop
//! ```
//!
//! The nets are in `parcel_runner/nets.rs`, which the transcript tests load
//! too: the protocol's conformance nets `parcel-distribution`, `transit`, whose
//! vehicles carry nets of their own (`get_state {"nested_id": ...}` reads
//! one), `wildlife`, whose species carry keys (`query {"filter":
//! {"function": "equal", "key": "class", "value": "Bird"}}` finds the birds),
//! `shop`, whose one transition reads a place that may be empty through a
//! survey arc, and `traffic-light`, whose `Go` takes every car waiting
//! while the light is green through a reset arc, and whose own controls
//! add a car and change the light (`press {"control": "car", "value":
//! "Taxi"}`). It carries the rest of PROTOCOL.md §11's conformance nets too:
//! `turns`, `levels`, `groups`, `workshop` (whose cracked pots
//! fail their firings, which put them back),
//! `cellar`, `harbour`, `odd-names`, `couriers` (whose orders and calls
//! each choose the courier they name), `roll-call` (whose roll call reads
//! the squads in the barracks without taking them), `trays` (whose unit,
//! a net with two ports, is handed an order and gives up its shots),
//! `post-office`, `ballroom` (whose dance takes a lady and a gentleman
//! from one floor), `kitchen` (whose cook waits for three eggs and no
//! sign in `Closed`, whose `Sort Fridge` takes, throws out and reads from
//! one place, and whose `Line Up` puts two soups and a salad on the
//! counter in the order its placement function gives), `depot` (whose
//! parcels are weighed against a parameter, held while no courier has
//! them, lifted two at a time by a filter over all and picked for a
//! pallet by a binding function), `crew` (whose search for a binding goes
//! back over two arcs on one place and past a guard's refusal), `bakery`
//! (whose transitions are timed, and whose buns proof until a bell lets
//! them go), `kiln` (whose pots are loaded, fired, shelved and packed
//! within their places' limits) and `scrapyard` (whose car, a net, is crushed
//! once its key `quiescent` says that nothing is left to do in it). This file
//! is the whole of what an author writes besides them.

use std::process::ExitCode;

#[path = "parcel_runner/nets.rs"]
mod nets;

fn main() -> ExitCode {
    // The executor the async functions run on, threads of its own; the
    // workshop's `Ship` asks it when its step has returned.
    let pool = nets::executor::Pool::new(2);
    petritype_runner::main_with_spawner(nets::registry(&pool.steps()), pool.spawner())
}
