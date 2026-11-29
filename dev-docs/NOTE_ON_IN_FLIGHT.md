# Why sequential firing marks the running transition in `in_flight`

A lesson from the Python library, kept here so that it carries into the
Rust engine. On 2026-09-28 (Python commit 58c6405, after 0.1.1) sequential
firing began to set `in_flight` to the chosen transition after stage one
and before stage two, and to clear it when the body returns or raises, as
concurrent mode always had. The change is in
`ExecutableGraphOperations.fire_one_transition`, the one function every
sequential entry point goes through.

## Why

A body can run for a long time: a slow API, a model fit, a scan over years
of data. The Petritype server's heartbeat could say that a step had been
running for fifteen minutes, but not in which transition, so a reader had
to infer it from the last one to finish. Naming it directly is the same
verdict with one inference fewer, and that inference is the one a person at
three in the morning gets wrong.

## Decisions

- **A field on the graph, not a callback.** A hook before the body would
  have served the server, but added a second mechanism for a fact the graph
  already had a place for. The rule: when a run-time fact has a home on the
  graph, put it there and let every reader read it, rather than adding a
  channel per reader.
- **Assign, never mutate.** The heartbeat reads on another thread.
  Replacing the set is an atomic reference swap in CPython, so a reader sees
  the old set or the new one; mutating one set in place would race. In Rust
  the field wants an atomic swap of an immutable value, or a lock.
- **Clear on failure**, in a `finally`, so that a stale name never blames a
  transition that finished long ago. In Rust: a guard whose drop clears the
  field, so early returns and panics behave as completion does.
- **No interrupt.** A synchronous body on a thread cannot be cancelled and
  its tokens are already consumed, so the library only reports. Killing and
  recycling is a platform policy, decided per net, above the library.
- **No start time.** The caller knows when it asked for the step. Keeping
  timestamps out keeps the graph a description of the net's state rather
  than a log.

## The runtime's observers, 2026-10-17

Python's sequential loop notified its observers only after a firing, so an
observer never saw the field set, and a strip of tiles drawing a run never
showed a body running for seconds as working. The sequential path gained
one notification per firing, after the assignment and before the body,
through an optional hook on the one firing primitive. The fact still lives
on the graph; the readers the runtime already notifies are now told when it
changes, in both modes. No launch record was added to the engine's log,
which keeps one record per firing.

## In Rust

A caller who wants the working moment fires in stages, `launch`, the body,
then `distribute`, as the Bevy viewer and the runner do, and `Launched` is
logged before the body runs. The sequential `step` stays the three stages in
one call with one `Fired`. A body inside an inner net runs inline in the
deep step, where staging from outside cannot name it, so
`Net::step_deep_staged_with` tells its observer which body is about to run;
the runner uses it. If an in-process consumer ever drives the sequential
driver and wants the moment, that driver can stage with a hook between
launch and run, a small change with no consumer today.
