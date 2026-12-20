# Adding proptest property tests

Property-based and stateful tests for `petritype-rs` using `proptest`, checking invariants across randomized nets, bindings, clocks, nesting, the wire runner, and layout.

## Setup and conventions

- `proptest = "1"` lives under `[workspace.dependencies]` and is added only as a `[dev-dependencies]` entry in `petritype`, `petritype-runner`, and `petritype-layout`. Published library dependencies and `wasm32-unknown-unknown` builds do not pull it in.
- Plain `proptest` with generated action lists (`Vec<Op>`) drives stateful tests; no extra state-machine macro crate is needed and `Net` does not need to be `Clone`.
- One integration test target per crate (`petritype/tests/proptest/main.rs`, `petritype-runner/tests/proptest.rs`, `petritype-layout/tests/proptest.rs`) keeps link time and `target/` size small.
- Default case counts keep `just check` (which runs tests three times) fast: `64–128` for pure oracles and `32–48` for stateful tests. Every suite honors `PROPTEST_CASES`; `just proptest` runs deeper sweeps (`PROPTEST_CASES=500`).
- Every net built in property tests calls `check_kept_answers(true)` explicitly so kept-answer invalidation is verified on every step even without the `check-kept-answers` feature.
- `FileFailurePersistence::Off` keeps the working tree clean. Any bug `proptest` finds is promoted to a named deterministic regression test in the relevant `tests/*.rs` file.
- No wall-clock sleeps: simulated time uses `ManualTime` and transition functions on threads use channel gates.

## Stages

Each stage lands green under `just check`.

1. **Stage 0 — Harness:** Workspace `proptest` dev-dependency, `petritype/tests/proptest/{main,common}.rs`, `just proptest` recipe, smoke test.
2. **Stage 1 — Binding search oracle (`petritype/tests/proptest/search.rs`):** Compare real binding search, enabling degree, and `batch` bindings against a brute-force reference oracle over take, read, reset, survey, inhibitor, weighted, shared-place, `same_key`, filters, guards, and place limits.
3. **Stage 2 — Core lifecycle (`petritype/tests/proptest/lifecycle.rs`):** Randomized action sequences mixing inline transition functions and gated ones on threads, `reserve`/`launch_reserved`/`cancel_reserved`, `pass_on`, `tries`, `batch`, `catch_up`, `cancel_in_flight`, `set_param`, `inject`/`take`, `enable`/`disable`, place limits, and `serde` snapshot/restore round-trips. Check token accounting, place limits, `Summary`, ended-firing return lists, event pairing, and kept answers.
4. **Stage 3 — Simulated clock (`petritype/tests/proptest/clock.rs`):** Randomized `ManualTime` sequences mixing `advance*`, `set_rate`, `set_param` (shifting due instants before/after `now`, negative waits), timed transitions, net-time and real-time deadlines, between-tries waits, `catch_up`, and `cancel_in_flight`. Check `rules/time.md`, `next_due`, kept-answer expiry, and sweep completeness.
5. **Stage 4 — Nets inside nets (`petritype/tests/proptest/nested.rs`):** Outer and inner sequences over subnet places (with port windows) and carried-net tokens (with reaches reading, writing, and removing), sharing a `ManualTime` clock. Check `rules/nets-inside-nets.md`, busy-token rules, port sync, reach room reservation, deep `cancel_in_flight`, and kept answers.
6. **Stage 5 — Runner and layout (`petritype-runner/tests/proptest.rs`, `petritype-layout/tests/proptest.rs`):** In-process `Owner` command-sequence fuzzing checking wire-vs-core agreement and clock errors; random net topologies checking `petritype-layout` totality, non-overlap, determinism, and `serde` round-trip.
7. **Async functions (`petritype/tests/proptest/asynchronous.rs`):** Random sequences over an async function on an executor polled by hand on the test's thread: fires, steps, polls, decisions to land, fail or move a loan out, real time past the limit, `catch_up`, `cancel_in_flight`, the executor letting go, the spawner taken off and given back. Check token accounting, that nothing is ever abandoned, that only a missing spawner refuses a launch, and that a loan moved out keeps its token in use until a call after it is dropped.
