# Operations and events (the rest planned, stage 8)

The list agreed with the owner on 2026-12-01, with the reason for each choice at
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
| `get_state` | A net | What changes: its marking, each transition's state, its counts and marking stamp, the clock, what it waits for | `get_state` |
| `get_tokens` | A net, a place, a range | Tokens of one place | `get_place_tokens` |
| `get_token` | A net, a token id | One token | Same |
| `query`, `distinct` | A net, a filter or a key | Matching tokens; a key's values | Same |
| `get_log` | A net, a position | That net's events from there on | Same |
| `subscribe`, `unsubscribe` | Nets, and a filter if wanted | Events from then on | Every event to every connection; `set_filter` |

**Driving a net**

| Operation | Takes | Answers | Today |
|---|---|---|---|
| `fire` | A net; a transition if wanted | The firing it launched, or that nothing could fire; with `wait`, its outcome | Same |
| `step` | A net | The firings it launched, a maximal step; with `wait`, their outcomes | Same |
| `launch`, `cancel` | A net; a transition, for its oldest reservation, or a firing by its id; for `launch` a value if wanted | As `fire`; a cancel, the firing with its end | Same |
| `start`, `stop` | A net | Done; the net then fires on its own, or stops launching | Same |
| `advance`, `set_clock_rate` | A net with a simulated clock; an instant, a length or the next due instant; a rate | The clock's new reading | Same |
| `reset` | A net | Done; the net is back at its initial marking | Same |
| `switch_on`, `switch_off` | A net, a transition | Done | Same |
| `set_parameter` | A net, a parameter, a value | Done | `set_param` |
| `press` | A net, a control, a value if it has one | What the control did | Same |

**Tokens from outside**

| Operation | Takes | Answers | Today |
|---|---|---|---|
| `inject` | A net, a place, a token | The new token's id | Same |
| `remove` | A net, a token id | The token | In the libraries, and a control's command |

**Whole nets**

| Operation | Takes | Answers | Today |
|---|---|---|---|
| `save` | A net | A document: its definition, its marking and its counts | In the libraries only |
| `restore` | A saved document | A new net's id | In the libraries only |
| `duplicate` | A net | A new net's id | In the libraries only |

## Events

Every event belongs to one net and carries that net's id, its sequence
number there, the net's marking stamp after it, and a time. An event in
an inner net is an ordinary event of that net; nothing wraps it.

| Event | Carries | When |
|---|---|---|
| `reserved` | The firing's id, the transition, each token taken or read with the arc that did it | A firing of a transition that waits for its launch is chosen |
| `launched` | The firing's id, the transition, each token taken or read with the arc that did it; for a reserved firing no tokens, and the value its launch carried | A firing's transition function starts |
| `landed` | The firing's id, each token produced with its arc, place, label, fill and keys; the transition function's note if it gave one; how long the function ran | A firing's outputs are placed |
| `failed` | The firing's id, its kind, the error, the tokens put back | A firing ended without landing |
| `try_failed`, `try_launched` | The firing's id, the try, its error or its launch | A try failed with tries left, or a later try launched |
| `function_returned` | The firing's id; the error, where it went wrong once let run on | The function of a failed firing, let run on, returned |
| `added`, `removed` | The place, the token, the ids of any nets it carries | A caller put or took a token |
| `switched` | The transition, on or off | The switch changed |
| `parameter_changed` | The parameter | A parameter was set |
| `enabled` | Each transition whose enabling degree, firable or waiting changed, with the new values and, for a timed one, the instant it is due | After any change that moves one |
| `clock` | The clock's reading and rate | The clock was advanced or its rate set |
| `started`, `stopped` | For `stopped`, the reason: asked, a failure, nothing left to launch, waiting (for a launch or the clock), or an instant reached | The net began or ceased firing on its own |
| `reset` | The new generation | The net returned to its initial marking |
| `replaced` | The new structure version | The net's definition was replaced |
| `discarded` | Nothing | The net is gone |

Gone: `fired` (a firing told in one piece), `nested` (the wrapper),
`fireable` (now `enabled`), `distributed` (now `landed`), `toggled` (now
`switched`); a timed transition coming due needs no event of its own,
since `enabled` tells when it is due. A replacement from a control's
command is told as `mutated` today (below).

A change through a port is two events, one in each net, that name the same
firing by its net's id and its number there.

## Refusals

One list, shared by the wire and both libraries: the error codes of
`PROTOCOL.md` §3, each part adding its own before it builds them.
`not_loaded` and `load_failed` go with `load` at stage 8.

A viewer may number the operations that change a net or whether it runs, and
one it sent before another already applied is refused `overtaken`
(`PROTOCOL.md` §6.7): a relay may deliver them out of order.

## Counts, stamps and versions

- **Four counts**, per transition and summed per net, one for each moment
  of a firing: reserved, launched, landed, failed. What has not ended is
  worked out, not stored.
- **Marking stamp**: moves once at each event that changes a place.
- **Running stamp**: moves as the net begins or ceases firing on its own.
- **Structure version**: moves at `replace`.
- **Generation**: moves at `reset`.

## The choices and their reasons

- **A net is named by its id in every operation.** Where it sits (its
  location) is something `list` and `get_state` report, never an address.
  The id still reaches a net whose token has moved or which is hosted
  elsewhere; a path does not.
- **A runner holds any number of nets, and `create` adds one.** Creating
  from a registered template is the old load-by-name; creating from a
  definition is new. `duplicate` and `restore` need it, since each
  produces a second net. Isolation stays a hosting choice: a platform may
  still create one net per runner.
- **`fire` and `step` answer at launch**, with the ids of the firings they
  started, and landing is told by events. Both take an option `wait`: the
  answer then comes when those firings have landed or failed. One answer
  per moment is the model's truth; waiting is a convenience over the same
  events, for scripts, tests and agents. A firing they reserve is listed
  apart, and no answer waits for it: its launch is a person's or a
  program's to ask for.
- **Events are per net, and a caller subscribes** to a net, with or
  without the nets inside it; a filter that hides tokens from a view is
  given with the subscription. No wrapper for inner nets. The event that
  adds a token says which nets it carries, by id, so a subscriber hears of
  a new net as it arrives. A script that fires and waits needs no
  subscription.
- **From outside, a token is injected or removed.** The model first had
  no replacement, so that "a token at rest never changes" had no
  exception; both libraries have since built one that keeps the token's id
  and position (`rules/from-outside.md` 1, 3), told as `mutated`, and
  stage 8 settles whether it joins the operations (`API_BUILD_PLAN.md`).
  In an encapsulated net, inject only at a port that takes tokens in and
  remove only at one that gives them out; a write that breaks a limit, or
  touches a token a firing holds, is refused with the reason, and a caller
  is not made to wait.
- **Save, restore and duplicate join the wire**, for nets whose types
  travel. `duplicate` is a save and a restore, and a restored net is a new
  net with a new id. **A save holds only landed work**, so a busy net can
  be saved without stopping it. The cost, stated: a transition function
  with effects outside the net may run twice after a restore, as after a
  retry.
- **Four counts** replace `step_count` and `fired_counts`. A reservation
  that a reset or a load ends is failed, kind `cancelled`, as a firing
  cancelled before its transition function started is. Not taken: a count
  of its own for an ended reservation, which leaves the first moment
  uncounted and adds an event. A reset builds the net anew, so they are
  zero unless its factory fires; a save keeps landed and failed and
  writes launched as their sum.
- **The model adds no control for handling failure** but a transition's
  tries and its switch-off (the reasons are in `failurerules.md`).
- **One list of refusals**: a code on the wire, an exception of that name
  in Python, an error value of that name in Rust, which never panics for
  one. A refusal is an operation that changed nothing; a transition
  function that fails is a different thing. The list is written out with
  the full specification, each refusal with the operations that can give
  it.
