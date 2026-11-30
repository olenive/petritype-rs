# Spec: subnet places, port places, the stepping rule and structured addresses

Agreed with Oleg on 2026-11-21, point by point, and built the same day in
both runtimes, on the wire and in the viewer, released in petritype-rs
0.2.0. The concept, with the reasons for each choice, is
`subnet-place-concept.md`. DESIGN §6.6 (the stepping rule) and §6.7
(subnet places), PROTOCOL.md §12 and the code carry the API and the
behaviour; this file keeps the definition both runtimes were built from,
the decisions, and the order of the work, which other documents cite by
step.

## 0. The principle

A place of a net may hold a net of its own: a **subnet place** holds a
**subnet**, separate and isolated, which the net around it reaches only
through **port places**, ordinary places of the subnet that its definition
marks as ports. Between a net and the nets inside it, the order of firing is
one rule per place that holds nets: inner first (the default), take turns,
outer first, or passive.

Three working rules run through the whole change:

- **Prefer what can be modelled in the net over a rule hidden in the
  engine.** No turn count, no handover firing, no edge that crosses two
  borders.
- **No character in a name has a special meaning.** Nothing is addressed by
  text joined with a separator; a reference to something inside another
  thing is a pair or a list of steps.
- **One way to say each thing, and no old behaviour carried along.** What
  this replaces is removed in the same change, and its users are fixed with
  it.

## 1. The rules, for both runtimes

### 1.1 Subnet places and port places

- A subnet place holds exactly one subnet, given when the outer net is
  built. It holds no tokens of its own, and no edge may name it.
- A port place must be an ordinary place or a place whose tokens carry
  nets, never a subnet place.
- The outer net refers to a port by a pair, the subnet place and the port,
  with no combined name. Place names stay unique within a net, and port
  names within a subnet.
- A port place has one queue of tokens and one set of ids, minted by the
  subnet, whichever net is looking at it. The outer net's edges, guards,
  queries and external input use it as any place.
- Nothing else of the subnet can be named by the outer net's transitions.
  The program itself may read a subnet, and step it and set its knobs
  inside a scope. Until closed nets (DESIGN §6.9) it could change it there
  too, as it could a token's net; now it writes a subnet's tokens only at
  its ports, unless the subnet is declared open, and only while every net
  around it is open.

### 1.2 Tokens, events, failure

A token crosses the border only through a firing of an outer transition, so
it gets a new identity, as in any firing. A change is told once, by the net
whose transition made it, and an inner firing's events are lifted into the
outer log. A failed outer firing restores what it took from a port as from
any place.

### 1.3 The stepping rule

Each place that holds nets has one rule. The default is inner first.

| Rule | Wire and Python name | Meaning |
|---|---|---|
| inner first | `inner_first` | the nets in this place fire until they are at rest before the net around them fires |
| take turns | `take_turns` | the net around them and each net in this place fire in turn |
| outer first | `outer_first` | the nets in this place fire only when the net around them and its turn-takers have nothing to fire |
| passive | `passive` | deep stepping never enters this place; the program or a body steps its nets |

One **deep step** of a net `N` fires at most one transition somewhere in `N`
or below it. It tries, in this order, and stops at the first that fires:

1. Every net in a place of `N` whose rule is inner first, in walk order: a
   deep step of that net.
2. The ring of `N`: `N` itself and every net in a place of `N` whose rule is
   take turns, in walk order, starting after the member that fired last and
   going round once. `N`'s turn is one firing chosen by `N`'s own selector;
   another member's turn is a deep step of that net.
3. Every net in a place of `N` whose rule is outer first, in walk order: a
   deep step of that net.

Walk order: places in declaration order, a place's tokens oldest first, a
token's nets in their declared order, a subnet place as one net at its
place's position.

What it replaced:

- One policy on the outermost net governed the whole tree, and every level
  below fired its own net before the nets inside it. The rule is now per
  place and applies at every level.
- The default was outer first; inner first is new and the default for both
  kinds of place.
- The interleaved ring held every net of the tree; the ring holds one level.
- The per-net policy (`DeepPolicy`, Python `deep_policy=`) and the separate
  passive setting are removed, with no period of deprecation.

A net is quiescent deep when it and every net in its non-passive places are
at rest, and a plain step fires only the net's own transitions, as before.
While an outer firing that touches a port place is in flight, the subnet
behind that port takes no turn. One firing happens at a time across the
tree in a deep step, except that an outer body may still run on its own
thread. Firing in parallel across levels was left out of this change; the
concurrent driver has done it since 0.4.0 (DESIGN §6.4, §13).

### 1.4 Definitions and saving

A subnet built through a template is stamped, and is saved, restored and
forked with the outer net; unstamped, it runs and the outer net cannot be
saved. In a saved marking a subnet place's entry is a list of one, the
subnet in its saved form, and a port's tokens are written once, in the
subnet's marking. The stepping rule is part of the definition and is not
saved.

## 2. The wire (PROTOCOL.md): version 2

Structured addresses change the meaning of an existing field, so the
protocol became **version 2**, and a reader of version 2 does not read
version 1.

### 2.1 Addresses

An inner net's `path` is a list of steps, one per level from the loaded net
down, `[]` being the loaded net: `{"place", "token", "net"}` for a net a
token carries, `{"place"}` for a subnet. This holds wherever a path appears.
Every name can be spelt, `/` and `#` included. `nested_id` stays the short
way to name one inner net, and a viewer builds its own breadcrumb text from
the list.

### 2.2 Subnet places and port places

- **Topology**: a subnet place carries `subnet: true`, its template's name
  as `type_name`, and its `ports`, each with the fields a place has; in the
  subnet's own topology a port carries `port: true`.
- **References**: wherever the outer net names a port, `port` stands beside
  `place`, on edges and on every token told of.
- **State**: a subnet place's entry carries its `subnet` (`nested_id`,
  `path`, `template?`, `count`) and each port's tokens.
- **Requests** that name a place take `port` beside `place`, or address the
  subnet and name the place alone. Filters apply per net, a port in its
  subnet.
- **One place, two views.** A port's tokens appear in both nets' states with
  the same ids, a change is told once, and a reader showing both applies it
  to both. After a change of a port, both nets' fireable sets are compared.
  How each net's `marking_version` moves was settled in PROTOCOL.md §12.7
  before any code: a change of a port raises both by one, and the
  notification that tells it carries both new values.

### 2.3 The stepping rule

A place that holds nets carries `stepping`, one of the four names of §1.3,
in place of `passive`.

## 3. Rust: the core crate

The builder's names are `port`, `subnet_place`, `port_of`, `stepping` and
`Net::set_stepping`, with `Stepping::{InnerFirst, TakeTurns, OuterFirst,
Passive}`; `Event::Subnet` and `DeepStep::Subnet` tell what happened inside.

**How a port place works.** The outer net has a real slot and `PlaceId` for
each port, a *window*, whose tokens live in the subnet: every function that
touches a place's tokens resolves a window to the port, so every id minted
into a port place is the subnet's. A first design had an outer firing borrow
the port's queue into the window for the length of the firing; a spike
dropped it, since the two nets' counts then differ during a flight, ids
collide, and two firings in flight on one port lose a token.

**Stepping.** `step_deep_staged` keeps its shape: turns ahead of this net's
own choice, the choice, turns behind it.

## 4. Rust: the runner

Addresses are lists of steps in the wire types, path resolution, lifted
events and inner nets' paths; the topology and state follow §2.2 and §2.3.
A subnet is one more inner net in the owner's records, with its own
version, topology, progress and fireable set, known at load and never
pruned. After a change of a port, both nets' fireable sets are compared. The
host server needs no change of its own.

## 5. Python

- `SubnetPlaceNode(name, graph, stepping="inner_first")` declares a subnet
  place, and `ListPlaceNode(..., port=True)` marks a port in the subnet's
  graph. `ListPlaceNode(..., nested=True, stepping=...)` sets the rule for a
  place whose tokens carry nets.
- An edge names a port with `Port("Level 3", "Lobby")` where it would name a
  place.
- Removed: `construct_graph(deep_policy=...)`, `ExecutableGraph.deep_policy`
  and `passive=True`.
- The two views of a port share one list of tokens, with ids minted by the
  subnet.
- **Graphviz**: a subnet place is one rounded box with a cell per port,
  showing each port's name and count, where its edges end; the ports are
  not drawn as nodes of their own.

## 6. The viewer and the layout crate

### 6.1 The protocol

The wire types, the address, the mirror's records and the breadcrumbs take
a path as a list of steps. A runtime that reports a version other than 2 is
refused with a clear message in the status line.

### 6.2 `petritype-layout`

A subnet place takes part in ranking as **one node**, an edge on a port
counting as an edge on it, sized for its port circles and its title. Port
circles sit inside the box, ordered by the transitions they join.

### 6.3 Closed

A rounded box titled with the place's name, a small circle per port with its
count, and the count of tokens inside. The outer net's arrows end at the
port circles. The box flashes when a transition fires inside it, which
needs the viewer to know which place a subnet's events belong to. A click on
the box selects the subnet place, one on a port circle the port place.

### 6.4 Opened

A selected subnet place opens as a selected token holding a net does
(Enter, a double-click, **Descend**, **Panel**, **Window**). A subnet's view
closes only on reset or reload, since a subnet lives as long as its net. In
the opened net a port place is drawn with one dotted outline, so that the
border is visible from inside; until 2026-11-28 it had a second ring, which
looked like a place nested inside a place. A change of a port is applied to
both views (§2.2).

### 6.5 The rest

- The inspector shows a place's stepping rule where it showed `passive`.
- The thumbnail gives a closed subnet place one cell, lit by activity at its
  ports and inside it; the history player shows counts at the port circles;
  the token filter and the view filter treat a port place as a place.
- Unfolding the box inside the outer drawing is not in this round.
- The web app and the share page are not changed in this round (they moved
  to version 2 on 2026-11-25).

## 8. Order of work

The plan: the whole change built before it is merged or tested by hand, on
one branch, `subnet-places`, in each of the three repositories, with one
commit per step, every commit passing its repository's gates on its own so
that any of them can be gone back to and tested; nothing to reach `main`
until all of it is built and Oleg has tested it, and then the three merge
together.

| Step | What | Where |
|---|---|---|
| 1 | The protocol text for version 2, §2 written into `PROTOCOL.md` | Python repo |
| 2 | Structured addresses and the version number, with the existing transcripts re-recorded | both runners, the viewer |
| 3 | The stepping rule per place, inner first as the default, the old policy and `passive` removed; `10_stepping_rules.json` | both runtimes, both runners, the viewer's inspector |
| 4 | Subnet places and port places in the Rust core, starting with the windows (§3) | Rust core |
| 5 | The rest of the Rust core: saving, forking, reading, depth, failure, the example, DESIGN and README | Rust core |
| 6 | The same in Python, with the Graphviz symbol | Python |
| 7 | Both runners, and `09_subnet_places.json` | both runners |
| 8 | The composite node in the layout crate | `petritype-layout` |
| 9 | The viewer: closed, opened, the two views kept level | viewer |

## 9. Out of scope

Firing in parallel across levels, which the concurrent driver does since
0.4.0. A step limit against a net that never rests. Unfolding a subnet
inside the outer drawing. A builder shorthand for a forwarding transition.
A place shared by sibling subnets. Moving the web app and the share page to
version 2, which the platform did on 2026-11-25.
