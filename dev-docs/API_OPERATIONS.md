# Operations and events

The list agreed with Oleg on 2026-12-01, with the reason for each choice at
the end. It goes with `API_MODEL.md` and `API_DEFINITION.md`. The "Today"
column says what the wire has now, specified field by field in
`PROTOCOL.md`; stage 8 builds the rest.

The same operations exist in three bindings: the wire, and each library's
own interface under the same names. An operation either succeeds or is
refused with a reason from one shared list; a library never panics or
raises anything else for a refusal.

## Operations

Every operation on a net names it by its id.

**The runner**

| Operation | Takes | Answers | Today |
|---|---|---|---|
| `describe` | Nothing | What is registered: templates, transition functions, guards, key functions, token types (whether each travels, its schema), the versions spoken | `describe` |
| `list` | Nothing | Every net the runner holds: id, name, template, where it sits | New |
| `create` | A definition, or a template's name with values; a drawing document if wanted; the clock, real or simulated with its starting instant | The new net's id | `load`, by name only |
| `replace` | A net, a new definition | The new structure version; tokens are carried over by place name | New |
| `discard` | A net | Done | New |

**Reading a net**

| Operation | Takes | Answers | Today |
|---|---|---|---|
| `get_definition` | A net | Its definition and structure version | Part of `get_state` |
| `get_drawing`, `set_drawing` | A net; a drawing document | The drawing document | Part of `get_state` |
| `get_state` | A net | Its marking, each transition's state (switched on, enabled, enabling degree, firable, the instant it is due, reserved, in flight), its counts and versions, the transition that landed last, the clock's reading, whether it is running or waiting | `get_state` |
| `get_tokens` | A net, a place, a range | Tokens of one place | `get_place_tokens` |
| `get_token` | A net, a token id | One token | `get_token` |
| `query`, `distinct` | A net, a filter or a key | Matching tokens; a key's values | Same |
| `get_log` | A net, a position | That net's events from there on | `get_log` |
| `subscribe`, `unsubscribe` | Nets, and a filter if wanted | Events from then on | Every event to every connection; `set_filter` |

**Driving a net**

| Operation | Takes | Answers | Today |
|---|---|---|---|
| `fire` | A net; a transition if wanted | The firing it launched, or that nothing could fire; with `wait`, its outcome | Same |
| `step` | A net | The firings it launched, a maximal step; with `wait`, their outcomes | Same |
| `launch` | A net; a transition, for its oldest reservation, or a reserved firing; a value if wanted | As `fire` | Same |
| `cancel` | A net; a transition, for its oldest reservation, or a reserved firing | The firing, failed as cancelled | Same |
| `start`, `stop` | A net | Done; the net then fires on its own, or stops launching | Same |
| `advance` | A net with a simulated clock; an instant, or "the next time anything is due" | The clock's new reading | New |
| `reset` | A net | Done; the net is back at its initial marking | Same |
| `switch_on`, `switch_off` | A net, a transition | Done | Same |
| `set_parameter` | A net, a parameter, a value | Done | `set_param` |
| `press` | A net, a control, a value if it has one | What the control did | Same |

**Tokens from outside**

| Operation | Takes | Answers | Today |
|---|---|---|---|
| `inject` | A net, a place, a token | The new token's id | Same |
| `remove` | A net, a token id | The token | In the libraries only |

**Whole nets**

| Operation | Takes | Answers | Today |
|---|---|---|---|
| `save` | A net | A document: its definition, its marking and its counts | In the libraries only |
| `restore` | A saved document | A new net's id | In the libraries only |
| `duplicate` | A net | A new net's id | In the libraries only |

## Events

Every event belongs to one net and carries that net's id, its sequence
number there, the net's marking version after it, and a time. An event in
an inner net is an ordinary event of that net; nothing wraps it.

| Event | Carries | When |
|---|---|---|
| `reserved` | The firing's id, the transition, each token taken or read with the arc that did it | A firing of a transition that waits for its launch is chosen |
| `launched` | The firing's id, the transition, each token taken or read with the arc that did it; for a reserved firing no tokens, and the value its launch carried | A firing's transition function starts |
| `landed` | The firing's id, each token produced with its arc, place, label, fill and keys; the transition function's note if it gave one; how long the function ran | A firing's outputs are placed |
| `failed` | The firing's id, its kind (its transition function, its placement function or a function of the net's failed, a copy of its token or of a net parameter failed, its result could not be placed, it ran out of time or past its deadline, it was cancelled), the error, the tokens put back | A firing ended without landing |
| `function_returned` | The firing's id; the error, where it went wrong once let run on | The function of a failed firing, let run on, returned |
| `added` | The place, the token, the ids of any nets it carries | A caller injected a token |
| `removed` | The place, the token id | A caller removed a token |
| `switched` | The transition, on or off | The switch changed |
| `parameter_changed` | The parameter | A parameter was set |
| `enabled` | Each transition whose enabling degree, firable or waiting (for a free token or a thread) changed, with the new values and, for a timed one, the instant it is due | After any change that moves one |
| `firable` | A timed transition whose delay has passed; whether it is still needed is settled with timed transitions | When it comes due |
| `started`, `stopped` | For `stopped`, the reason: asked, a failure, quiescent, or only reservations left | The net began or ceased firing on its own |
| `reset` | The new generation | The net returned to its initial marking |
| `replaced` | The new structure version | The net's definition was replaced |
| `discarded` | Nothing | The net is gone |

Gone: `fired` (a firing told in one piece), `mutated`, `nested` (the
wrapper), `fireable` (now `enabled`), `distributed` (now `landed`),
`toggled` (now `switched`).

A change through a port is two events, one in each net, with the same
firing id.

## Refusals

The shared list, opened at stage 1 with the codes both runners answer
with today; each stage adds its own here before it builds them.

`unknown_method`, `invalid_params`, `not_loaded`, `load_failed`,
`unknown_net`, `unknown_place`, `unknown_transition`, `unknown_token`,
`unknown_control`, `invalid_token`, `not_serializable`,
`encapsulated_net`, `unsupported`, `internal`.

Added at stage 3: `not_enabled`, `outranked`, `tokens_being_read`,
`carrier_busy`, `waiting_for_thread`, `function_still_running`,
`thread_unavailable`, `net_function_failed`, `held_by_firing`,
`net_held`, `not_reserved`.

`not_loaded` and `load_failed` go with `load` at stage 8. `unsupported` is
never sent by the Python runner.

## Counts and versions

- **Four counts**, per transition and summed per net, one for each moment
  of a firing: reserved, launched, landed, failed. For a transition that
  does not wait for its launch, reserved and launched are equal. What has
  not ended is reserved less landed and failed; the firings in flight are
  read from the firings, since a reservation a cancel ends was never
  launched.
- **Marking version**: moves once at each event that changes a place.
- **Structure version**: moves at `replace`.
- **Generation**: moves at `reset`.

## The choices and their reasons

- **A net is named by its id in every
  operation.** Where it sits (its location) is something `list` and
  `get_state` report, never an address. The id still reaches a net whose
  token has moved or which is hosted elsewhere; a path does not.
- **A runner holds any number of nets, and
  `create` adds one.** Creating from a registered template is the old
  load-by-name; creating from a definition is new. `duplicate` and
  `restore` need it, since each produces a second net. Isolation stays a
  hosting choice: a platform may still create one net per runner.
- **`fire` and `step` answer at launch**, with the
  ids of the firings they started, and landing is told by events. Both
  take an option `wait`: the answer then comes when those firings have
  landed or failed, with what each produced or its error. One answer per
  moment is the model's truth; waiting is a convenience over the same
  events, for scripts, tests and agents. In a library `fire` hands back
  the firing, and the caller may wait on it. A firing they reserve is
  listed apart, and no answer waits for it: its launch is a person's or
  a program's to ask for, with `launch`.
- **Events are per net, and a caller subscribes**
  to a net, with or without the nets inside it; a filter that hides tokens
  from a view is given with the subscription. No wrapper for inner nets.
  The event that adds a token says which nets it carries, by id, so a
  subscriber hears of a new net as it arrives. A script that fires and
  waits needs no subscription.
- **From outside, a token is injected or removed,
  never changed.** Replacing a token is a remove and an inject, with a new
  id, so "a token at rest never changes" has no exception. In an
  encapsulated net, inject only at a port that takes tokens in and remove
  only at one that gives them out; inject into a full place is refused,
  as is a remove below a minimum or of a token a firing in flight is
  reading (refused with the reason; a caller is not made to wait).
- **Save, restore and duplicate join the wire**,
  for nets whose types travel (known at build; `describe` says).
  `duplicate` is a save and a restore, and a restored net is a new net
  with a new id. **A save holds only landed work**: a firing in flight is
  saved as not yet launched, its taken tokens back in their places, which
  is what a failed firing already does to them. So a busy net can be saved
  without stopping it. The cost, stated: a transition function with
  effects outside the net may run twice after a restore, as after a retry.
- **Four counts, reserved, launched, landed and failed**, one for each
  moment, replace `step_count` and `fired_counts`. What has not ended is
  worked out, not stored. A reservation that a reset or a load ends is
  failed, kind `cancelled`, as a firing cancelled before its transition
  function started is. Not taken: a count of its own for an ended
  reservation, which leaves the first moment uncounted and adds an event.
  A reset builds the net anew, so they are zero unless its factory fires;
  a save keeps landed and failed and writes launched as their sum, since
  it holds only landed work.
- **A transition function that fails stops the net that was started**,
  with everything inside it, unless its transition declares that a failure
  switches it off; the stop names the net and the firing that failed,
  firings in flight land, and the failed firing's tokens go back. **The
  model adds no control for handling failure** but a transition's tries
  and that switch-off (Oleg: leave it to the net's designer rather than
  add control surfaces; the two were added on 2026-12-14,
  `failurerules.md`). A designer who expects a failure catches it in the
  transition function and produces a token along an ordinary output arc to
  a place such as "Failed orders", so the failure path is drawn with the
  arcs the model already has. Considered and not taken: a special arc for
  failed work.
- **One list of refusals**, shared by the wire and both libraries: a code
  on the wire, an exception of that name in Python, an error value of that
  name in Rust, which never panics for one. A refusal is an operation that
  changed nothing; a transition function that fails is a different thing.
  The list is written out with the full specification, each refusal with
  the operations that can give it.
