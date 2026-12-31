# The firing benchmark

What one firing costs, measured alike in both libraries: one small net
that uses what an ordinary net uses at every firing, run from N tokens until
nothing is left to do; what a run and a firing of a tiny net cost, from many short
runs; what a firing costs in a net that carries other nets; and what a step
pays for the nets held still. Rust runs it with `just bench` (`petritype/benches/firing.rs`); the
Python library builds the same nets and cases from this description.

Decided 2026-12-21: a report only. Nothing in either library changes for
it, and no gate runs it, since its figures depend on the machine and its
load. It needs no benchmark library: a clock, and the median of repeats.

## The net

Eight places, each holding whole numbers (`u64` in Rust, `int` in Python),
and five transitions, declared in this order. Every input arc takes or
reads one token and every output arc puts one, but Sort's two, which put
none or one each. Every output token is new (nothing is passed on), and
everything else is the default: no timing, priority, selector, retries or
filters, auto-concurrency 1, and no nets inside tokens.

- **Places:** Source, Settings, Shifted, Scaled, Even, Odd, Pairs, Done.
- **Initial marking, for N even and 2 or more:** Source holds 0, 1, …,
  N − 1, oldest first; Settings holds one token, 3; the rest are empty.

| Transition | Input arcs | Output arcs | Guard | Function |
|---|---|---|---|---|
| Shift | `number`: takes from Source | `shifted`: one to Shifted | | `number + 1` |
| Scale | `number`: takes from Shifted; `factor`: reads Settings | `scaled`: one to Scaled | | `number * factor` |
| Sort | `number`: takes from Scaled | `even`: 0 to 1 to Even; `odd`: 0 to 1 to Odd | | the number along `even` if even, else along `odd` |
| Pair | `even`: takes from Even; `odd`: takes from Odd | `total`: one to Pairs | | `even + odd` |
| Halve | `total`: takes from Pairs | `half`: one to Done | `odd_total`, of `total` | `(total - 1) / 2` |

```text
shift(number)         = number + 1
scale(number, factor) = number * factor
sort(number)          = along even: number, if number is even
                        along odd:  number, otherwise
pair(even, odd)       = even + odd
odd_total(total)      = total is odd            # Halve's guard
halve(total)          = (total - 1) / 2
```

So Shift is a plain take and produce, Scale has a read arc, Sort puts its
token in one of two places, Pair is a join of two places and Halve has a
guard. An even number plus an odd one is odd, so the guard is asked at
every firing of Halve and never refuses: a guard that refuses leaves tokens
behind to be searched past, which is a cost of another kind.

## What a run does, for N tokens

- **Firings:** Shift, Scale and Sort N times each, Pair and Halve N / 2
  times each: 4N, four for each token of Source. The cost of one firing is
  the time until the net is at rest divided by 4N.
- **Final marking:** Settings holds 3; Done holds 6i − 2 for i from 1 to
  N / 2, oldest first (4, 10, 16, …, 3N − 2), which sum to N(3N + 2) / 4;
  every other place is empty. Shift makes 1 to N and Scale 3 to 3N, whose
  evens (6, 12, …) and odds (3, 9, …) meet in order in Pair as 12i − 3.
- **Whatever the order of firing:** each place has one transition putting
  into it, which fires one at a time and takes the oldest token, so the
  count and the final marking, Done's order included, are the same in
  every mode.
- **The order matters to the cost:** with the default choice, the first
  declared, a sequential run fires Shift until Source is empty, then Scale,
  and so on, so a place holds up to N tokens. A step, and a round of a
  concurrent run, fires each transition at most once, so the tokens move
  as in a pipeline and no place holds more than a few.

## The cases

For each case of this net and for N = 1 000 and N = 10 000: three samples
not timed, then at least nine timed (eleven in Rust), each one run on a
fresh net. Building the net and attaching an observer are not timed. After
each run, untimed, the case checks that 4N firings launched and landed,
none failed, nothing is in flight or enabled, and the marking is the one
above, and stops the benchmark if not. It reports the median, least and
most nanoseconds per firing.

| Case | How the net is driven |
|---|---|
| `run`, the main figure | a sequential run until nothing is left to do, every function inline, nothing observing or recording |
| `step` | `step` in a loop until it launches nothing, inline |
| `fire` | `fire` naming each transition, in the order the sequential run fires them (Shift N times, Scale N, Sort N, Pair N / 2, Halve N / 2), inline |
| `concurrent` | a concurrent run, inline |
| `observed` | `run`, with one observer attached that does nothing |
| `recorded` | `run`, with the net keeping its record of events, read after the timing and checked to hold one launch and one landing for each firing |
| `threads` | `run`, with no function declared inline, so each runs on a thread |
| `runner`, Python's alone | the net served by the protocol runner in the same process (`Process.serve`, stdin a pipe, stdout in memory), every function inline, timed from writing `start` until the runner writes `execution_stopped`, and checked through `get_state` and `get_place_tokens`, to show what the runner adds over the library |
| `plain` | the same functions called directly, a list for each place, in the order of the sequential run, for scale; each call counts as a firing |

## Small nets

What a program that runs many small nets pays. The echo net, declared
acyclic: Inputs, holding 0, 1, …; Outputs; and Echo, which takes one number
from Inputs and gives it back as a list along its arc of any number to
Outputs. A sample is R sequential runs (200 unless `--runs` says), each of
a fresh net from 1 token, or from 5, timed from just before the run to its
end and checked after it: the net at rest, a firing landed for each token and none
failed, nothing left in flight, and Outputs holding the tokens in order.
The straight line through the medians at 1 and 5 firings gives what a run
and what a firing cost, in microseconds.

| Case | How Echo's function runs |
|---|---|
| `small-inline` | inline |
| `small-thread` | on a thread |
| `small-async` | async: in Rust on a Tokio runtime with threads of its own, made once and not timed; in Python on the run's own event loop |
| `small-observed` | inline, with an observer that keeps each event (Rust keeps a clone), checked to hold one launch and one landing for each firing |

## Nets inside nets

What a call pays to look through the nets inside its own, in Rust; Python
has no such case yet. The echo net, inline, from 1 000 tokens, with one more
place, Desks, which holds autonomous nets. Each has a place
Forms, holding R tokens, and Sign, which takes one, waits for its launch and
has an auto-concurrency of R, so that a step reserves R firings and leaves
nothing enabled. Building and reserving are not timed. After each run the
case checks that every token of Inputs was echoed in order and that every
reservation stands.

| Case | How the net is driven | Desks holds |
|---|---|---|
| `fire-1x100`, `fire-10x100`, `fire-100x10` | `fire` naming Echo, once a token | 1 net with 100 reservations, 10 with 100, 100 with 10 |
| `run-1x100`, `run-10x100`, `run-100x10` | a sequential run | the same |

A call looks through the nets inside its own, so a firing costs more beside
more nets. Costing more for more reservations in each would be a fault, and
was one once: a run beside 10 nets took over three times as long.

## Steps and the nets held still

What a step pays for finding which nets its net holds still
(`rules/nets-inside-nets.md` 21). A net with no place of nets should pay
nothing, and one with such a place little until a transition waits for a busy
net. Python steps the same five nets by a script of its own, `just
bench-holds` (`scripts/holds_benchmark.py`), with its own names.

Each step launches and lands one inline firing, of a transition `Turn n`,
which takes the token of its own place `Wheel n`, a whole number, and puts it
back. Only `Wheel 0` holds a token, 1.

| Case | Python's | The net |
|---|---|---|
| `step-small` | `small` | `Turn 0` to `Turn 2`, no place of nets |
| `step-large` | `large` | `Turn 0` to `Turn 2999`, no place of nets |
| `step-at-rest` | `at-rest` | the yard: 99 cars at `Lot`, one at `Bay`, no operator |
| `step-held` | `held` | the same with one operator, and the car at `Bay` busy, so that `Crush` waits for it and holds it still |
| `step-deep` | `deep` | the yard with one operator and no car at `Lot`; at `Bay` a net whose one place, `Hold`, driven, holds a net, and so on, the fourth a car, busy |

- **The yard:** `Lot` and `Bay`, driven, whose tokens are nets;
  `Operators` and `Scrap`, whole numbers; `Crush`, inline, which takes the
  net at `Bay` as `car` and an `operator`, and puts 1 into `Scrap`; then
  `Turn 0`.
- **A car:** `Jobs`, holding 1 and 2; `Done`; and `Work`, which moves a job
  from one to the other, on a thread in Rust and async in Python. A car is
  busy while the function of its `Work`, fired there by name, waits for the
  sample to end.

A sample is 300 calls of `step` on a fresh net, after one that is not timed,
and is checked: each step landed one firing, and what should be held still
refuses a step. The figures are nanoseconds per step.

## One net among many

What a call on one net costs beside the others its place holds, in Rust:
`just bench-many-nets` (`petritype-runner/benches/many_nets.rs`, in the
runner's crate because half its cases are served). Any call here should cost
nearly the same among 3 000 nets as among 3: a tick that reaches each of N
nets would otherwise cost N times N, as it once did.

The outer net, declared exposed, has a port Nets, whose tokens each carry
one net, autonomous; Tick, which takes a number;
and Go round, which takes a net and passes it back. A carried net has a
port In and Work, which takes a number from it. Every function is inline and
nothing is left to fire in any carried net.

| Case | What one call does |
|---|---|
| `reach`, `change`, `fire-inside` | `nested_scope` on one net: reading a count; a put and a remove; a put and a `fire` of Work |
| `read` | `nested` of one token |
| `put`, `remove` | a new net put into Nets; one removed |
| `fire`, `fire-any` | `fire` naming Tick; an unnamed `fire`, which asks whether a net inside has a turn first |
| `move` | `fire` naming Go round |

Each is measured on the program's own net (`no`), through a `Host` nobody
listens to (`alone`) and one a viewer listens to (`watched`), among 3 and
3 000 nets: the median nanoseconds per call of eleven samples of 300 calls,
two before them not timed, each call reaching another part of the place. A
table alone, and no JSON.

## Output

A table on the terminal, and with `--json PATH` the same as JSON: the
library, language and version, the machine (`cpu`, `os`, `arch`,
`logical_cpus`), the `toolchain` (compiler or interpreter version), the
`commit` and whether there were `uncommitted_changes`, the `date` in UTC,
`warm_up`, `repeats`, the `unit` (nanoseconds per firing), for each case
and N its `case`, `how`, `tokens`, `firings`, `runs`, `median`, `min`,
`max` and `samples`, and under `small_nets` each small-net case's `case`,
`how`, `runs`, `tokens`, `us_per_run` and `us_per_firing`.
