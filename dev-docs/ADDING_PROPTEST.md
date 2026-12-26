# Adding proptest property tests

Property-based and stateful tests with `proptest`, checking invariants across randomized nets, bindings, clocks, nesting, the wire runner and the layout.

## Conventions

- `proptest` is a workspace dependency used only as a dev-dependency of `petritype`, `petritype-runner` and `petritype-layout`, so published crates and `wasm32-unknown-unknown` builds do not pull it in.
- Stateful tests drive generated action lists (`Vec<Op>`) with plain `proptest`; no state-machine crate is needed and `Net` need not be `Clone`.
- One program of property tests per crate (`petritype/tests/proptest/main.rs`, `petritype-runner/tests/proptest.rs`, `petritype-layout/tests/proptest.rs`) keeps link time and `target/` small.
- Default case counts keep `just check`, which runs the tests three times, fast: 64 to 128 for pure oracles, 32 to 48 for stateful tests. Every suite honours `PROPTEST_CASES`; `just proptest` runs 500.
- Every net built in a property test calls `check_kept_answers(true)`, so kept answers are checked at every step without the `check-kept-answers` feature.
- `FileFailurePersistence::Off` keeps the working tree clean. A bug `proptest` finds becomes a named deterministic test in the relevant `tests/*.rs` file.
- No wall-clock sleeps: simulated time uses `ManualTime`, and transition functions on threads wait at channel gates.

## The suites

The stage numbers in their module documentation are the order they were added in.

1. **Binding search** (`petritype/tests/proptest/search.rs`): the search, the enabling degree and batch bindings against a brute-force oracle, over every kind of input arc, shared places, `same_key`, filters, guards and place limits.
2. **Firing** (`lifecycle.rs`): random actions over inline and gated transition functions, reservations, passing on, tries, batches, catch-up, cancels, writes, switches, limits and save and restore, checking token accounting, limits, summaries, events and kept answers.
3. **The simulated clock** (`clock.rs`): advances, rates, parameters that move due instants, timings, deadlines and waits between tries, against `rules/time.md` and `next_due`.
4. **Nets inside nets** (`nested.rs`): subnet places and carried nets with reaches on one `ManualTime`, against `rules/nets-inside-nets.md`.
5. **Runner and layout** (`petritype-runner/tests/proptest.rs`, `petritype-layout/tests/proptest.rs`): the wire against the core, and the layout's totality, non-overlap, determinism and `serde` round trip.
6. **Async functions** (`asynchronous.rs`): an executor polled by hand, checking token accounting, that nothing is abandoned, that only a missing spawner refuses a launch, and that a loan moved out keeps its token in use until dropped.
7. **Shapes that follow parameters** (`shapes.rs`): a net built with any values and then set to others, its subnet and its carried nets among them, restored and duplicated, keeps its places, transitions and values; and a form is refused by a net built with other values than it says.
