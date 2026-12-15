# Timed transitions: the stage's specification

The stage after Firing (`API_BUILD_PLAN.md`). The model is decided and is in
`API_MODEL.md`, "Timed transitions"; the plan's notes for this stage are in
`API_BUILD_PLAN.md`, "For each stage's specification". This file holds the
order of work and what building found; the rules are in `clockrules.md`.
Built in both libraries from one set of rules, then in the viewer.

## The rules

`clockrules.md` holds the rules of a net's clock: what Oleg has decided,
what was proposed and accepted, and what building settled.

## Order of work

Each step is built in both libraries from one rules file in the same
words, verified, aligned, and then followed by the viewer where it shows.

1. **The clock, with nothing timed yet.** One source of real time for the
   engine; a clock chosen when a net is made and shared down its tree;
   every instant on it; `advance` and the rate; "rechecked every" on the
   net's clock; the clock on the wire.
2. **Timed transitions in the engine.** The timing function and the
   standard three; enabled noted after every event; due and firable; a
   net that waits; late things; a firing's deadline; the two tests of
   `clockrules.md`.
3. **A firing's deadline on the net's clock**, beside the real-time
   limit, once timed transitions are aligned.
4. **The wire and the recordings.** What a state and the `enabled`
   notification tell; conformance nets on a simulated clock, their
   instants unmasked.
5. **The drawings and the viewer.**
6. **Tests still tied to real time** moved to a time source moved by
   hand; the examples and the documents.

## Found while building

**Step 1, the clock** (built and aligned in both libraries, 2026-12-12).

- Three calls beyond the rules, the same in both: `set_clock`, which gives
  an outermost net at rest a new clock and is how a runner's `load` gives
  a net the clock it was sent; `clock_rate`; and `real_time`, the source
  of a net's clock, which a runner needs for a body's duration.
- A fault found and fixed: a runner read the clock once for each input,
  so a landing handled together with an `advance` was told at the reading
  before it. Each instant is now read as it is told, and the owner is
  handed none.
- On the real clock two launches within one millisecond now share an
  instant, and are told apart as on a clock that stands still.
- Left for later steps:
  - the Rust runner's own loop is not woken when a `ManualTime` is moved,
    since nothing over the wire can make one; its tests feed the wake
    (step 6);
  - the viewer drops the instant it hands the runner's owner, and chooses
    what its activity picture's wall-clock decay means on a simulated
    clock (step 5);
  - a save keeps no clock (step 4, and stage 8).

**Step 2, timed transitions in the engine** (built and aligned in both
libraries, 2026-12-12).

- Noting since when a transition is enabled is cheap: a change already
  marks the answers it reaches, the marks now name the timed transitions
  among them, and only those are worked out again.
- What is noted is what holds once a change is whole, not at each event
  inside it, so a token taken and put back within one change does not
  start a wait over. A reading in the middle of a change tells what was
  last noted.
- A length is drawn in the largest of `d`, `h`, `min`, `s`, `ms` in which
  it is a whole number, for a timing's row and a recheck's alike.
- A designer's timing may not bear a standard timing's name.
- A run tells one reason for not being at rest, in the order: a launch
  waited for, the clock, tokens in use, held still.
- Due order is built strictly: of the timed transitions due at one
  priority only the earliest due are offered, also when that one cannot
  launch. Whether it stays so is an open question.
- Faults found and fixed: a Rust run could sleep through a due time that
  passed while it looked elsewhere; a Python due instant past the last a
  datetime holds raised from every reading and now fails the timing.
- Left for later steps:
  - the runners answer a `fire` before its due time as a failed function,
    do not wake at a due instant, and stop a waiting net as one with
    nothing enabled (step 4);
  - a length given as a parameter is a native length in each library and
    will be a number of seconds on the wire (step 4).

**Step 3, a firing's deadline on the net's clock** (built and aligned in
both libraries, 2026-12-12).

- The real-time limit's path is reused, with a kind of failure of its
  own.
- Which limit ended a firing is the one the net first finds passed, and
  the real-time limit where one look finds both. Telling which was
  reached first meant noting every firing whenever a clock is moved,
  which was built in Rust and taken out.
- A deadline the clock already reads at the launch fails the firing at
  once, its body never started.
- What is due at one instant in one net is taken in a fixed order: timed
  transitions, rechecks, deadlines.
- Faults found and fixed in both: a recheck was counted from the reading
  taken after its guard ran; a run about to end or sleep did not see
  that its last asking let something launch; instants near the end of
  the clock's range raised.
- Left for later:
  - a net with a firing in flight can enter a tree that goes by another
    clock, its firing keeping the old clock's instants; it is to be
    refused, as `set_clock` is (with step 4);
  - a run and a firing in flight in a net no step enters: a Rust run
    waits for it and lands it, a Python run does not (stage 6, with
    which nets a run minds);
  - the runners tell `deadline_passed` under another kind (step 4).

**Step 4, the wire and the recordings** (built and aligned in both
libraries, 2026-12-12).

- The wire uses the libraries' own names, and a length is a number of
  seconds. A `fire` before its due time has a code of its own, `not_due`.
- Nothing is sent when a transition comes due on a clock that moves: the
  state tells `due`, and a reader knows from when. A runner that is not
  running sets no timer.
- After every change of the clock a runner looks at the net once, then
  tells the clock and what changed. A first build looked only where the
  tree declared a timed transition, so whether an `advance` asked
  external state again hung on an unrelated declaration.
- `start` takes `until`, so a timed net runs through its due instants on
  a clock that stands still.
- One new conformance net, `bakery`, on a clock that stands still, with
  three transcripts whose instants are recorded as they are.
- Not in a recording: a deadline reached while a body is held open across
  requests, with its abandonment and return. A replay follows each body
  to its landing before the next request. Both runners' own tests cover
  it.
- A transition not yet due that a firable one of higher priority would
  hold back tells what outranks it too; a refusal names the clock first.
- Found, and open: on a clock that stands still a parameter set from
  outside can move a due time to before the reading, so its firing is
  told late. Built so; whether it stays is being asked.
- Left for later:
  - a body's refused write that would bring a net under another clock is
    told as kind `result` in Rust and `body` in Python; `body` is right,
    as for every refused write (step 6);
  - a save keeps no clock and no start (stage 8).

**Step 5, the viewer** (built 2026-12-12).

- The viewer reads the wire with a lenient reader of its own, so it
  built against the libraries with few changes and read the new things
  wrong: a transition not yet due was drawn as outranked, a deadline's
  failure as a body's, and lengths of time were counted by its own clock
  against instants on the net's.
- It keeps each net's clock: the library's for a net in process, and for
  one over the wire the last reading told, carried forward at the rate
  told. A transition that comes due with no event lights from that.
- The words of a timing come from the library's one writer for both
  kinds of net.
- Not here yet: running until an instant; the clock over a relay, whose
  server has no route for it; loading a remote net on a simulated clock
  from the viewer.
- Found beside the stage: four page tests had waited for a `step` request
  since Fire came to send `fire`; and the stand-in server sent no
  heartbeat, which is how a viewer learns that another client stopped a
  net.

**Step 6, tests off real time, an example, the documents** (2026-12-12).

- Tests of what is on the net's clock moved to a clock that stands still
  or a source moved by hand; what is truly real time stays: the
  real-time limit, a body's duration, bounds that only stop a hang, a
  heartbeat's period, a run's pace.
- Each library gave a timing to an existing example in place of a new
  net: Python's traffic monitor samples `every 5min`, Rust's web scraper
  fetches `every 2s`, both on a simulated clock run to `until`.
- One public writer of a length's words in each library.
- Left as it was: the Rust runner's own loop waits in the machine's
  time, so its tests feed the wake by hand; waiting on the clock's
  source would need new public names and would serve tests only.

