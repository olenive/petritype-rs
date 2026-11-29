# Refusing a reach outside the ports

The findings written 2026-11-23 for Oleg's decision, as step 3c of the
edges spec, on whether a net that marks ports may be reached outside them,
and what was decided. Both stages are built in both runtimes: DESIGN §6.9
has the rule, the owner's words and the reasons, and
`petritype/src/closed.rs` the checks. This file keeps the findings, the
choices weighed, and where the build went past them.

## The decision, and the two stages

Oleg went further than the findings' recommendation (choice A, bodies
only): no token is to be injected into a net from outside, by a body or by
the program, unless the net's definition says it expects that, erring on
the side of being too strict.

- **Stage one, 2026-11-23.** A net that marks any place as a port is
  closed: from outside, for a body of the net around it, the program and
  its drivers and the runner's `inject` alike, tokens are put, taken,
  removed, replaced or set only at its ports. A net that marks no port
  stays open. A net may declare itself open (`NetBuilder::open`, Python
  `open=True`), and its topology shows `open: true`. A body is refused the
  knobs and firing by name of a held net that marks a port.
- **Stage two, 2026-11-28**, approved on 2026-11-27 ahead of the notice to
  the games' agents planned for it, so that a drawing and the code cannot
  disagree. Every net is closed unless it declares itself open; a body is
  refused the knobs, the controls and firing by name of every net it
  holds, is held to its edge's `reaches`, and writes no closed net inside
  the one it holds; and a closed net shields the nets inside it.
- **Built differently from the findings.** The proposed
  `NetError::OutsidePorts` became two errors, `NetError::ClosedNet` for a
  token and `NetError::HeldByBody` for a knob (Python `ClosedNetError` and
  `HeldByBodyError`). The program, its drivers and the runner are under the
  rule too (§5 proposed leaving them out), and a net's own control handlers
  are inside it. The plan to fail a firing whose edge's `reaches` names
  something that is not a port was built the other way round: what is
  checked is the body's writes, held to the ports its edge names, and naming
  a port the net lacks is no error.
- **What broke in petritype-rs at stage one**: one runner test, which
  injected into a level's `Arena` by path; its hero now walks in from the
  lobby.

## The findings, as written for the decision

The rule agreed in outline: a net that marks any place as a port can be
reached from the net around it only through its ports, a body that touches
another of its places fails the firing, and a net that marks no port stays
open. What follows is the record of 2026-11-23; where it differs, the
decision above has replaced it.

### 1. What reached into a net from outside on 2026-11-23

A mutate or mutate-where edge on a place of nets lends `&mut Net` (or, in
Python, the live token), so anything; a consuming edge hands over the token
to do anything with and return; read edges read (in Python anything, on the
author's promise); a snapshot or survey is a build error in Rust and a deep
copy under a new `net_id` in Python; guards and key functions read. The
program reaches in through `nested_scope`, `subnet_scope` and the drivers,
the runner's `inject` by `path` or `nested_id` appends to any place, and a
control's handler can do what the program can. The runners' `step`,
`enable`, `disable`, `set_param` and `press` take no `path`.

### 2. Who writes outside the ports

Counted on the `edges-spec` branches: **no body breaks.** No body in
petritype-rs, Python petritype, graph-tactics, Cyberpunk2020-Simulation or
Unfamiliar wrote outside the ports of a net with ports. Every place
graph-tactics' bodies write in a unit or a soldier is one of its trays, so
the game can mark its trays as ports and keep working.

The writes outside the ports of a net with ports came from the program and
the runner: three `subnet_saving` tests setting a subnet's parameter,
tie-break or switch inside `subnet_scope`; the drivers' `OnFailure::Disable`
switching off a failing transition inside a subnet; one runner test, and its
Python twin, injecting into `Arena` by path; graph-tactics' `GameNet::deal`
and `GameNet::clear`; loading, importing, forking and resetting a marking in
both libraries; and stepping. Writes into nets with no port: 33 in Rust, 23
in Python, and the games'.

### 3. What touching covers

Refused from outside, on a net that marks a port: putting, taking,
removing, replacing or mutating a token in a place that is not a port;
setting a parameter, a switch, a stepping rule, a selector or a tie-break;
firing a transition by name; importing a marking; emptying its log;
`subnet_scope`, since a subnet place is never a port; `nested_scope` on a
place that is not a port. Kept: anything at a port; reading anything, since
a read leaves the net as it was and guards and key functions read inside
already; and stepping, since the net's own rules choose what fires, and a
passive place exists so that an outer body can step its nets, as
Cyberpunk's bodies step an ICE ladder.

`subnet_scope` is the hard case. A body is handed tokens, never its own net,
so the callers of `subnet_scope` are the program, the drivers and the
runner: their tool for setting up, resetting, switching off a failure and
stepping a subnet alone.

### 4. Where the rule lives, and what a refusal is

**Rust.** A private mark on each net of a token a body holds, set through
`Nested::nets_mut`: by the mutate borrow until the body returns, and by
`consume` until the token lands in a place again, so that it travels with
the token to a worker thread. Every public writing method checks it first,
at the cost of a field and the place's `port` flag; no global state, no
unsafe code. A body that swaps a token's net for one it built has made a new
net, and is let through.

**Python.** The same mark on each inner graph that stage 1 hands a body. A
body holds the live graph and can edit `place.tokens`, `graph.params` or
`graph.disabled` directly, so stage 1 also records the ids and objects of
each private place's tokens, with the net's parameters and switches, and
stage 3 fails the firing on any difference. A change inside a token object
of a private place goes unseen, the author's promise, as a write through a
read edge is.

**A refusal** is an ordinary failed firing in both runtimes, restoring what
any failure restores. What the body did before the refusal stays done.
Rolling the inner net back would need a copy of it per firing: a fork in
Rust, which needs templates and `serde`, or a deep copy in Python.

### 5. Who is outside

Proposed under the rule: a body of a transition of the net around it, by any
edge; a body two levels up, through the middle net's mark; a guard or key
function of the net around it, which only reads. Inside: the net's own
bodies, guards and keys. Proposed outside it: the program, its drivers and a
control's handler, since `subnet-place-spec.md` §1.1 already lets the
program step or change a subnet inside a scope; and the runner's `inject`,
as a person at the viewer trying a net.

### 6. The choices

- **A. On for every net that marks a port, for bodies.** Breaks nothing
  counted in §2, protects every net with ports from the day it marks them
  with nothing to switch on, and makes its drawing true: the ports are
  marked, and an edge's `reaches` names where it ends inside.
  **Recommended**: one rule with no switch, the one subnets already have at
  build.
- **B. On only where asked**, by a net (`b.sealed()`) or by an edge's
  `reaches` as a limit on its body. Breaks nothing until used, but protects
  only what asks, in the edge form a net's author cannot insist, and it adds
  a second word beside `port` for one idea and a field on the wire.
- **C. Nets in tokens now, subnets later.** A subnet is held to its ports
  for bodies already when the net is built, since an outer edge can name
  only a port, so for bodies C is A. What it leaves for later is holding the
  program and the runner too, which would break the uses of §2 that are not
  bodies.

### 7. Building A

Built: the Rust and Python checks with their tests, the conformance net
`post-office` and the nineteenth recorded fixture, `19_closed_nets.json`,
and the documents. A body's refusal is a `failed` firing, as the findings
planned; beyond them, the runner answers a refused `inject` with a new error
code, `closed_net`, and writes `open: true` on an open net's topology. The
protocol stays version 2.
