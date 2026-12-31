# A net's definition as data (planned, stage 7)

The format agreed with the owner on 2026-12-01, with the reason for each choice
at the end. It goes with `API_MODEL.md`. Until it is built a runner
describes a net as its topology (`PROTOCOL.md` §5.1), and the format takes
the topology's names for what has been built since: a transition's `runs`,
`tries`, `wait_between_tries`, `switched_off_when_failed`, batch bounds,
`net_time_deadline` and `placement_function`; an input arc's `list_of`
and `cancels_reserved`; an output arc's `count`, `at_least`, `at_most` and
`passes_on`; and a reach's entries.

## What a definition is

One JSON document that describes one net: its places, transitions and arcs,
and the names of the code each transition runs. It is the same document in
three uses:

- what a library derives from a net written in code;
- what a runner reports when asked to describe a net;
- what a caller sends to create a net.

A definition holds no code. It names functions, key functions, token types
and templates that a programmer registered in the runner, and a runner
refuses a definition that names one it does not have. It holds only what
changes what the net does, so two nets with equal definitions behave
identically.

## Example

```json
{
  "format": 1,
  "name": "Kitchen",
  "parameters": [{"name": "rush", "type": "bool"}],
  "places": [
    {"name": "Orders", "type": "Order", "port": "in",
     "keys": [{"name": "table", "field": "table"}]},
    {"name": "Cooks", "type": "Cook"},
    {"name": "Pass", "type": "Plate", "capacity": 2, "port": "out"}
  ],
  "transitions": [
    {"name": "Cook order", "function": "cook_order", "auto_concurrency": 2,
     "inputs": [
       {"name": "order", "place": "Orders", "does": "take"},
       {"name": "cook", "place": "Cooks", "does": "read"}
     ],
     "outputs": [
       {"name": "plate", "place": "Pass"}
     ]}
  ],
  "initial_marking": {"Cooks": [{"name": "Ana"}, {"name": "Ben"}]}
}
```

## The parts

**The net**

| Field | Meaning | If absent |
|---|---|---|
| `format` | The version of this format | Required |
| `name` | The net's name; a template's name when it is one | Required |
| `exposed` | Anyone outside may write any place | Encapsulated: written only at its ports |
| `parameters` | Named values the net carries, each with a type | None |
| `selector`, `tie_break` | How a conflict is settled: a registered name, or a built-in rule | The built-in default |
| `real_time_limit`, `tries`, `wait_between_tries`, `switched_off_when_failed` | What its transitions take unless they say | 300 seconds, 1 try, a wait doubling from 1 second, not switched off |
| `places`, `transitions` | Below | Required |
| `controls` | Buttons a viewer shows; a press asks registered code for one command | None |
| `templates` | Definitions this document carries for its subnets and for nets in tokens | None |
| `initial_marking` | Place name to a list of tokens, or to a number for a quantitative place; a reset returns to it | Every place empty, every quantity 0 |

**A place**

| Field | Meaning | If absent |
|---|---|---|
| `name` | Unique in the net | Required |
| `type` | A token type registered in the runner | Required, unless `subnet` |
| `capacity`, `minimum` | The most tokens it may hold, and the fewest a firing leaves | No capacity; a minimum of 0 |
| `quantity` | `"whole"` or `"real"`: a quantitative place, holding a number in place of tokens; `capacity` and `minimum` are then its limits, and `minimum` may be below zero | A place of tokens |
| `port` | `"in"`, `"out"` or `"in_out"` | Not a port |
| `keys` | Named values worked out from each token | None |
| `holds_nets` | Its tokens carry nets; gives the built-in `quiescent` and `completed` keys | They do not |
| `templates` | For a place that holds nets, the templates its nets are built from (decided in principle, 2026-12-12) | Any |
| `subnet` | The place stands for one net: `{"template": name}`, with values for its parameters and an initial marking if wanted | An ordinary place |
| `autonomous` | For a place with nets: the engine fires them | `true`; `false` is driven |

A key is `{"name", "field"}`, a field of the token's data, or `{"name",
"function"}`, a registered function, which in a place that holds nets may
read the net the token carries. Its `kind` is `"string"`, `"whole"`,
`"boolean"` or `"real"`, and it says whether it may be absent; where the
token's type says, both are read from there. A runner's description adds,
for each place, whether its type travels and, if it does, the JSON Schema
of its tokens; a caller does not send these.

**A transition**

| Field | Meaning | If absent |
|---|---|---|
| `name` | Unique in the net | Required |
| `function` | A registered transition function | Required, unless the transition only moves amounts |
| `binding` | The binding function, with its arguments, which decides what a firing takes, the amounts its arcs on quantitative places move among them | The engine's own search for a binding |
| `placement_function` | A registered placement function | Results by name or by type |
| `guard`, `priority` | Registered names, or standard guards with their arguments; a priority may also be a number | No guard; priority 0 |
| `auto_concurrency` | A number, at least 1 | 1 |
| `runs` | `"thread"`, `"inline"` or `"async"` | `"thread"` |
| `per_thread` | How many calls of its transition function count as one thread against the thread limit, at least 1 | 1 |
| `real_time_limit`, `tries`, `wait_between_tries`, `switched_off_when_failed` | Its own | The net's |
| `batch_at_least`, `batch_at_most` | It fires in batches, from the least to the most times | Not a batch transition |
| `waits_for_launch` | A firing chosen for it is reserved until a launch is asked for | `false` |
| `reads_external_state` | `{}`, or with `recheck_every` (seconds) and `what` | Unmarked |
| `timing`, `net_time_deadline` | A timing function with its arguments: `{"function": "every", "seconds": 300}` | Firable as soon as enabled; no deadline |
| `switched_on` | Its switch when the net is built | `true` |
| `inputs`, `outputs` | Its arcs, in order | None |

**An arc.** An input arc is as the topology has it (`does`, `list_of`,
`at_least`, `count` on an inhibitor arc, `filter`, `reaches`,
`cancels_reserved`), naming a place, or `{"place", "port"}` for a subnet's
port. A subnet place named without a port may only be read: the arc reads
its net, with the `quiescent` key. An input may instead name a net
`parameter` the transition function is handed, or ask for the `firing`,
which tells its id, its launch instant, the time it has left, whether it
was abandoned and its launch value. An output arc is as the topology has it
(`count`, or `at_least` and `at_most`; `passes_on`). On a quantitative
place an arc has no `list_of` and no `filter`, but an `amount`: a number,
the arc weight, or a name that the binding function gives a value at
launch. An output may instead leave its amount to the transition function,
within its most. An arc's identity is its transition, its direction and its
name: `Cook order/in/order`.

## What is laid over a definition

- **A drawing document**: groups, a place's fill, positions. It can be
  replaced on a running net, and a name in it that the definition lacks is
  refused. In code a group is still written on its place; the library
  derives both documents.
- **A hosting document**: which machine runs which part. Not built.

## The standard exchange format (PNML)

PNML is the XML format of the standard for exchanging Petri nets between
tools (ISO/IEC 15909-2). Checked against papers by its authors on
2026-12-01: its core has nets, places, transitions, arcs, pages and
reference nodes, each with an id; an arc names its source and target; a
reference place stands for a place on another page; anything a tool adds
goes in a `toolspecific` element. The place/transition net type adds only a
marking on a place and a weight on an arc. Not checked: the labels of the
high-level net type.

This format stays our own. An export to PNML comes later, for analysis
tools (`FUTURE.md`); it needs every place, transition and arc nameable by
one string, which names give. It will be an approximation for nets with
read, reset or inhibitor arcs, and will say so.

## The choices and their reasons

- **Every arc has a name.** Callers, events and drawings all need to point
  at an arc, and a name that is also the transition function's argument
  keeps code and drawing saying one thing. Rust transition functions take
  inputs by position, so each Rust arc declares its name beside it.
- **An initial marking is part of the definition**, kept apart from the
  structure. A reset needs something to return to, and a net with its
  initial marking is how the field treats a net. Only for types that
  travel; first tokens of other types exist only in code.
- **A key is a field or a registered function**, the field the ordinary
  form. Keys are what queries, viewers and the standard filter functions
  refer to.
- **A transition function's result is given per output arc, by name.**
  Routing by position (Rust's tuples) and by type are idioms that reduce
  to it.
- **Our own JSON, not PNML.** What PNML standardises is what an export
  carries; everything that makes a net executable would sit in private
  elements either way.
- **Only what changes behaviour is in the definition.** Equality then means
  something, which replacement, comparison and a structure version rest
  on, and a drawing can be rearranged without touching a running net.
- **A subnet is always a net instance of a named template**, registered in
  the runner or carried in the document. One rule serves subnets and nets
  in tokens, and a shape is written once. A template carried as data
  cannot change shape with its arguments; one registered in code can.
