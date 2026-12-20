# A net's definition as data

The format agreed with Oleg on 2026-12-01, with the reason for each choice
at the end. It goes with `API_MODEL.md`. The document is built at stage 7;
the transition fields that stage 3 built are already in the wire's topology.

## What a definition is

One JSON document that describes one net: its places, transitions and arcs,
and the names of the code each transition runs. It is the same document in
three uses:

- what a library derives from a net written in code;
- what a runner reports when asked to describe a net;
- what a caller sends to create a net.

A definition holds no code. It names transition functions, guards,
priorities, selectors, key functions, token types and templates that a
programmer registered in the runner, and a runner refuses a definition that
names one it does not have. It holds only what changes what the net does, so
two nets with equal definitions behave identically.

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
| `real_time_limit` | Seconds of real time a firing of any of its transitions may take, unless the transition says | 300 |
| `places`, `transitions` | Below | Required |
| `controls` | Buttons a viewer shows; a press asks registered code for one command | None |
| `templates` | Definitions this document carries for its subnets and for nets in tokens | None |
| `initial_marking` | Place name to a list of tokens, or to a number for a quantitative place; a reset returns to it | Every place empty, every quantity 0 |

**A place**

| Field | Meaning | If absent |
|---|---|---|
| `name` | Unique in the net | Required |
| `type` | A token type registered in the runner | Required, unless `subnet` |
| `capacity`, `minimum` | The most and the least tokens | No limit |
| `quantity` | `"whole"` or `"real"`: a quantitative place, holding a number in place of tokens; `capacity` and `minimum` are then its limits, and `minimum` may be below zero | A place of tokens |
| `port` | `"in"`, `"out"` or `"in_out"` | Not a port |
| `keys` | Named values worked out from each token | None |
| `holds_nets` | Its tokens carry nets; gives the built-in `quiescent` key | They do not |
| `subnet` | The place stands for one net: `{"template": name}`, with values for its parameters and an initial marking if wanted | An ordinary place |
| `autonomous` | For a place with nets: the engine fires them | `true`; `false` is driven |

A key is `{"name", "field"}`, a field of the token's data, or `{"name",
"function"}`, a registered function. In a place that holds nets, a key's
function may read the net the token carries. It says which of four it is, as `kind`:
`"string"`, `"whole"`, `"boolean"` or `"real"` (a number with a fraction),
and whether it may be absent; where the token's type says, both are read from
there.

A runner's description adds, for each place, whether its type travels and,
if it does, the JSON Schema of its tokens. A caller does not send these.

**A transition**

| Field | Meaning | If absent |
|---|---|---|
| `name` | Unique in the net | Required |
| `function` | A registered transition function | Required, unless the transition only moves amounts |
| `guard`, `priority` | Registered names; a priority may also be a number | No guard; priority 0 |
| `auto_concurrency` | A number, at least 1 | 1 |
| `per_thread` | How many calls of its transition function are counted for each thread of a run's capacity, each running on a thread of its own, at least 1; 1 when inline | 1 |
| `real_time_limit` | Seconds of real time one of its firings may take, more than 0; a firing that runs out fails with `timed_out` | The net's |
| `inline` | `true`: the transition function runs on the engine's own thread, and its limit is checked only when it returns | `false`: on another thread |
| `waits_for_launch` | `true`: a firing chosen for it is reserved, its tokens held, until a launch is asked for | `false` |
| `reads_external_state` | `{}`, or with `recheck_every` (seconds) and `what` (a short text): a guard, filter or priority reads what the net does not hold, so its answer is never kept | Unmarked |
| `amounts` | The amounts function, with its arguments, that gives every named amount on the transition's arcs | Needed only if an arc names an amount |
| `timing` | A timing function with its arguments: `{"function": "every", "seconds": 300}`; standard ones are `after`, `every` and `daily_at` | Firable as soon as enabled |
| `switched_on` | Its switch when the net is built | `true` |
| `inputs`, `outputs` | Its arcs, in order | None |

**An input arc**

| Field | Meaning | If absent |
|---|---|---|
| `name` | Unique among the transition's inputs; the transition function's argument | Required |
| `place` | A place's name, or `{"place", "port"}` for a subnet's port. A subnet place named without a port may only be read: the arc reads its net, with the `quiescent` key | Required, unless `parameter` or `clock` |
| `does` | `"take"`, `"read"` or `"inhibit"` | `"take"` |
| `count` | A number (the arc weight) or `"all"` | 1 |
| `at_least` | With `"all"`: tokens that must be present | 0 |
| `filter` | A filter function with its arguments: `{"function": "greater_than", "key": "amount", "value": 1000}`; with `"inhibit"`, what counts | Any token |
| `reaches` | For a token that carries a net: the ports the transition function may write | None |
| `parameter` | In place of `place`: the transition function is handed this net parameter | Not a parameter |
| `clock` | In place of `place`, `true`: the transition function is handed the instant of its launch on the net's clock | Not the clock |
| `firing` | In place of `place`, `true`: the transition function is handed its firing, read-only: its id, the time left, whether it has been abandoned and the value its launch carried | Not the firing |

The four names follow from two fields: take a number is an **arc**, take all
a **reset arc**, read a number a **read arc**, read all a **survey arc**. An
**inhibitor arc** hands the transition function nothing and enables its
transition only while fewer than `count` matching tokens are present.

A filter is a registered function. On an arc with a number as its `count`
it is asked of one token; on an arc whose `count` is `"all"` it may instead
be given all the tokens and return the subset to use. The standard ones,
which every runner has, compare a key with a fixed value or a net
parameter: equal, not equal, less than, at most, greater than, at least;
`one_of` takes a set of values; `all_of` joins several filters, or several
guards; `absent` and `present` ask whether a token has a key at all. A key
that may be absent is equal to nothing and has no order when it is
missing, so only "not equal" and `absent` accept such a token. A
key that is a number with a fraction is compared by order only, and takes
no part in pairing, which is the standard "same key" guard across two
inputs.

**An output arc**

| Field | Meaning | If absent |
|---|---|---|
| `name` | Unique among the transition's outputs; names the transition function's result | Required |
| `place` | As for an input | Required |
| `most` | The most tokens one firing may produce along it | 1 |
| `at_least` | The fewest: 1 for an exact output, 0 for one that may produce nothing | 1 |

On a quantitative place an arc has no `count` and no `filter`. It has an
`amount`: a number, the arc weight, or a name that the transition's amounts
function gives a value at launch. An output may instead leave its amount to
the transition function, within its `most`.

An arc's identity is its transition, its direction and its name:
`Cook order/in/order`.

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
  form. It follows the guard's rule, the same answer for the same token.
  Keys are what queries, viewers and the standard filter functions refer
  to.
- **A filter is a function**, with standard ones that take their arguments
  from the definition, so that no second mechanism of declared clauses is
  needed and a caller without registered code can still write the common
  conditions (`API_MODEL.md` has the reasons).
- **A key may be a number with a fraction**, which must be finite, is
  compared by order only and takes no part in pairing: thresholds on
  measured values are common, and equality between fractions gives wrong
  answers.
- **A transition function's result is given per output arc, by name.**
  Routing by position (both libraries) and by type (Python) are idioms that
  reduce to it. Free routing chooses only among the declared output arcs and
  within each arc's most, since room is reserved per arc at launch. Left
  stated, not solved: a transition that routes freely may declare an arc no
  firing uses.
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
