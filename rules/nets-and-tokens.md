# Nets and tokens

## A net

### 1. What a net is

A net is made of places, transitions and the arcs between them. Its
marking is the tokens in its places and the numbers in its quantitative
places.

Once a net is built, what it declares is fixed: its places, its
transitions and its arcs, the limits they declare, its keys and its
ports. Two things are not fixed with them:

- **The value of a net parameter.** A limit declared as a net parameter
  is read at the parameter's current value (`arcs.md` 6,
  `quantitative-places.md` 38). The declaration itself stays fixed.
- **Whether the nets of a place are autonomous or driven,** which the
  program can change (`nets-inside-nets.md` 1).

### 2. Names, and how the faults of a net are reported

**Names.** Within one net, each of these names must be unique:

- the name of a place, among all the places the net declares,
  quantitative places included;
- the name of a transition, a parameter or a control, each among its
  own kind;
- the name of a key, among the keys of one place;
- the name of an input arc, among the input arcs of one transition, and
  the name of an output arc, among its output arcs.

None of these names may be empty. The name of a group, of a template
and of a designer's function of a kind listed in rule 13 may not be
empty either. No name and no parameter's value may contain half a
character, which could not be written as UTF-8.

**One refusal reports every fault.** When the library refuses a net as
it is built, or as its topology is read, the refusal reports every
fault the net has. The first fault is worded exactly as it would be if
it were the only one, and the refusal has that fault's kind. Each
other fault follows, once.

The faults are reported in the order in which the net declares its
parts:

1. The net's own settings, its parameters first.
2. Its places. For each place: its name, type, capacity, minimum, keys,
   whether its nets are autonomous, its group, and then the tokens it is
   built with.
3. Its transitions. For each transition: its settings, in the order in
   which these rules first name them; then its input arcs; then its
   output arcs. The faults of one arc come in this order:
   - its name;
   - its place;
   - whether it takes, reads or inhibits there;
   - how many;
   - which ones;
   - whether it cancels what is reserved;
   - what it reaches;
   - what it shares with another arc on its place;
   - what a function gives it or asks of it.
4. A cycle, if the net is declared to have none.

The faults of a topology are reported in the order of the topology's
lists, with its arcs after its transitions. If a part of a topology
does not have the shape required, the library reports each field the
part lacks and each field of the wrong type. It reports nothing about
what that part would mean as a whole.

Three more points decide what is reported:

- **A fault that involves two parts is reported at the later part.**
  For example, a name given twice is reported at its second use.
- **A fault is reported once, without what follows from it.** A part
  that is refused for a fault of its own is not used to check any other
  part, and a fault that only follows from a fault already reported is
  left out. For example, a capacity of 0 is reported alone: the
  minimum, the initial marking and the arcs that depend on that
  capacity are not checked against it.
- **Long lists of tokens are shortened.** If one place cannot hold more
  than three of its tokens for the same reason, the library reports
  three of them and says how many more there are.

### 3. Net parameters

A net can declare named parameters.

- A guard, priority, selector, timing, deadline, wait between tries,
  binding function or transition function is handed the parameters it
  names.
- A standard filter can compare a key with a parameter.
- A designer's filter is handed only its token, or only its tokens if
  it is a filter over all. A key function is handed only its token.

A function that is handed a parameter receives the parameter's current
value. Nothing the function does to that value changes the net.

### 4. Groups

A group is a named set of places and transitions of one net. A node can
be in at most one group. Groups do not change how a net runs.

**Drawn:** a dotted frame around the group's nodes, titled with the
group's name.

## Places and tokens

### 5. What a place holds

A place of tokens accepts only tokens of the one type declared with it.
A quantitative place holds a number and no tokens
(`quantitative-places.md`).

### 6. A place is a bag, kept in order of arrival

A place is a bag. For an arc of a number, the order of the tokens in
its place does not affect whether its transition is enabled.

A place keeps its tokens in order of arrival. When the engine picks the
tokens for a firing, it searches oldest first, and so it takes the
oldest tokens that give a binding. This order is fixed, so a run that
fires one firing at a time makes the same choices every time it is
repeated.

The oldest tokens are not always the ones taken. For example:

- a guard, or what another arc of the transition needs, can lead the
  engine's search to a younger token (`enabling.md` 3);
- a binding function can choose any of the candidates it is handed
  (`enabling.md` 16).

A filter over all is handed the tokens oldest first.

### 7. Token ids, and where a token is

Every token has an id. The id is unique within the token's net and is
never reused.

A token is never in two places at once. At any moment, one of these is
true of it:

- **It is in a place.** Any number of firings can read it while it
  stays there (`arcs.md` 8).
- **A firing has taken it.** It is then in no place, and that one
  firing has it (`arcs.md` 7).

A token that is back in its place after a failed firing can still be
in use. This is so while an abandoned function that was handed the
token is still running (`arcs.md` 7).

A net carried by a token, at any depth, is carried by that token alone.
The library keeps this true as follows:

- A put, build, load or restore is refused if it would give a place a
  token whose net is already in a place (the same place included), or
  whose net a firing holds. A firing holds a net if it took or reads
  the token that carries it, or if its abandoned function still has
  that token.
- One call that gives the same net twice is refused.
- A call that takes tokens out of a place can give their nets back to
  that place.
- To move a net, a program first takes it out of its place. A program
  that wants the same data in two places makes a copy.
- When a firing lands, it can move a net that it took in two ways.
  Either the token that carries the net is passed on (`arcs.md` 19), or
  a new token returned by the transition function carries the net.

### 8. Changing a token's value

No arc changes a token's value in place. To change a value, a firing
takes the token and produces a new token, with a new id, along an
output arc.

A net carried by a token is different. It changes in place, and the
token keeps its id.

**NaN and the infinities.** A real that is a token, or part of a
token, can be a NaN or an infinity, so that a broken sensor does not
stop a net.

- JSON has no number for these values. In a save and on the wire, the
  library writes them as the texts `"NaN"`, `"Infinity"` and
  `"-Infinity"`. It reads each text back as that value wherever the
  type asks for a real.
- Where the type allows a text as well as a real, the library reads
  these texts as texts, and it refuses to save the number there.
- A NaN is equal to nothing, not even to itself, so no comparison finds
  a token by a NaN.
- Amounts, limits, keys, parameters and clock readings must be finite.

## Keys

### 9. Keys, and when they are worked out

A place can declare keys. A key is a named value that the library works
out from each token of the place. A key is a string, a whole number,
true or false, or a number with a fraction.

A place that holds nets also has the key `quiescent`, which the library
defines. `nets-inside-nets.md` 24 says what it means and when it is
worked out. The rest of this rule and rule 12 are about the keys that a
place declares.

**When a token's keys are first worked out.** The library works out a
token's keys when the token lands in the place. For a token that a
write brings in, it works them out once, when it checks the write,
whether it then makes the write or refuses it (`from-outside.md` 2).
The token keeps its keys while it is in the place and while a firing
holds it.

**When they are worked out again.** The library works out a token's
keys again when the token is replaced, and when a net it carries
changes, at any depth. It does so at these times:

- **For one call:** once, when the call ends, however many times the
  call changed them. If something reads the keys before the call ends,
  they are worked out at that first read instead.
- **In a run:** before each launch that follows a change, once for each
  state the run launches from. The run does this before launching
  because it launches nothing once a key has failed.

The library does not work the keys out again in these two cases:

- **A token passed back to its place with its nets unchanged** keeps
  the keys it has. The exception is a token that has no keys (rule 12):
  its keys are worked out when it lands, as for any token that enters a
  place.
- **A token that is used up**, meaning that it is in no place and held
  by no firing when the call ends. The same holds for any token inside
  it.

### 10. A key that may be absent

A key can be declared as one that may be absent. Such a key may be
missing from a token. A missing key is equal to nothing and has no
order.

### 11. Comparing keys

A key with a fraction is compared by order only, never for equality. A
key that is true or false has no order.

### 12. A key that is not allowed, or that fails

**A key that is not allowed.** A key must be finite, and must not
contain half a character. A token with a key that breaks this is
refused wherever it would enter a place:

- A firing that would land such a token fails.
- If a transition function puts such a token into a net carried by a
  token it took, the library refuses the put as it is made, and the try
  fails (`nets-inside-nets.md` 15).

**A key that fails when it is worked out again.** When a net carried by
a token changes, the library works out the token's keys again (rule 9).
This fails if the key function raises an error, or returns a key that
is not allowed. When it fails:

- The change to the carried net stands.
- The token stays without keys until a later change, or its landing in
  a place, gives it valid keys.
- The error goes to whoever made the change. If a firing holds the
  token and the call that made the change has already ended, the error
  goes to the call that ends the firing.
- A call raises the error. A run ends with it, as it does with a failed
  firing. The protocol runner answers the request with `key_failed`.

## The functions a net is given

### 13. Functions that must give the same answer for the same inputs

Each of these functions must change nothing, and must give the same
answer whenever it is given the same inputs: a guard, filter, key,
priority, selector, timing, deadline, wait between tries, binding
function and placement function. The engine may therefore keep an
answer until something the function reads changes.

There is one exception. A guard, filter, priority or binding function
whose transition declares that it reads external state may give a
different answer in a new piece of work (rule 14).

### 14. Reading external state, and when a function is asked again

**Declaring external state.** A transition must declare that it reads
external state if its guard, filter, priority or binding function reads
something the net does not hold, such as the time of day. The
declaration may also say how often to ask again. The net then asks the
function again in each piece of work.

A piece of work is one of these: a choice of what to fire, a step, a
round of a run, or a report of the net's state.

**When the engine asks a function again.** Within one piece of work,
the engine never asks a function twice with the same inputs. It asks a
function again only in these cases:

- about other tokens;
- after a change in the net that reaches what the function reads;
- in a new piece of work, if the function reads external state or if
  its earlier call failed.

A function given to several transitions is asked once for all of them.

The inputs of two calls are the same if all of these are the same:

- the tokens, which must be the same tokens, handed in the same way;
- the parameters;
- the figures of each level;
- the limits of each arc that the function is handed.

**A call that fails.** A call that fails gives no answer. For the rest
of its piece of work, the engine does not make the call again: whatever
needs the answer gets the same failure. The answers that other calls
gave still stand.

Some calls are made only to work out why a place's limit holds a
transition back. If such a call fails, the failure is reported to
whoever asks why. It does not end a choice of what to fire that is made
in the same piece of work, because a choice does not ask why.

A fire of that transition by name does ask why, and so it meets the
failure. A failure that is met in the search for a binding is another
matter: it does end the choice.

**One answer for each piece of work.** Within a piece of work, the one
answer a function gave stands. A transition whose guard says no is not
enabled in that piece of work, and it does not hold back any transition
of lower priority.

### 15. One name, one function

Within one net, a name stands for exactly one function among the kinds
listed in rule 13. Keys are not counted here.

- A function used as two kinds counts as two functions. A filter of one
  token and a filter over all are two kinds.
- A deadline and a wait between tries count as timings.

Some standard names are closed to a designer's function:

- no designer's function may take the name of a standard filter or a
  standard guard;
- no designer's timing or deadline may take the name of a standard
  timing;
- no designer's wait between tries may take the name of a standard
  wait;
- no designer's binding function may take the name of a standard
  binding function.

**Drawn:** a transition that declares that it reads external state has
a row in its box, `reads external state`. The row continues with
`: the clock` if the declaration says what it reads, and with
`, rechecked every 1s` if it says how often.

## When parts of a net are validated

### 16. Validation when a part is created and when the net is built

Every library validates the entire net when it is built. It checks each
part individually and checks the parts against one another.

If validation fails, the library refuses to build the net and reports
all faults together, in the order specified in rule 2.

A part that can be constructed independently of the net is also
validated when it is created. If validation fails, the library refuses
to create the part and reports all faults in that part.

Which parts can be constructed independently depends on the language.

- In Python and TypeScript, places, arcs, reaches, timings, transitions
  and controls are constructed independently.
- In Rust, only a control is constructed independently. Places, arcs,
  reaches, timings and transitions are declared incrementally through
  the net builder and are complete only when the net is built.

For example, an oven with a capacity of zero trays is refused as soon
as it is constructed in Python or TypeScript, and when the net is built
in Rust.

The same validation rules apply to a part whether it is checked
independently or as part of the complete net.
