# From outside a firing

These rules say what a program, its drivers or a runner can do to a net
between its firings and beside them. Firing a net is in `firing.md`.

## Writes

### 1. What the program can write

The program can do the following to a place of tokens, wherever the
rules of encapsulated nets allow (`nets-inside-nets.md`):

- put tokens into the place;
- take its oldest tokens out;
- remove a token by its id;
- replace a token;
- set all of the place's tokens.

At a quantitative place it can add an amount, remove an amount or set
the number, under the same rules (`quantitative-places.md`).

### 2. A write is checked as a whole, and reports every reason

The library checks a write as a whole before anything changes. A
refused write changes nothing.

**Every reason is reported.** A refused write reports every reason that
applies at the moment it is asked, each once. The first reason leads:
the refusal has that reason's kind. The other reasons follow as
`also`, in the words of the message, in its fields and on the wire.

**The order of the reasons.** The reasons come in five steps, from what
never changes to what changes soonest:

1. **The caller may change nothing there, or what is named does not
   exist.** A reason of this step is reported alone. "The caller may
   change nothing there" goes first. It is about who is asking. A place
   that is not a port and a firing that holds the net are reasons of
   steps 3 and 5, and can be reported with other reasons.
2. **What is given cannot be in the place.**
   - For tokens: each token's type, then each key, then the nets that
     the token carries.
   - For a parameter: a value of another kind, or a value that is not
     data; otherwise each arc whose limits the value contradicts
     (`arcs.md` 6).
   - For an amount: one that is not a number of its place's kind; one
     that is not above 0 when it is added or removed; or one that its
     place's absolute tolerance covers. The last of these is reported
     in place of the reasons of step 4, and in place of the amount
     being read.
3. **The net's definition does not let the write in.** First a place
   that is not a port, then each encapsulated net around, the nearest
   first.
4. **The place as it stands.** A token that the place does not hold;
   the place's capacity, counted over every token given; the place's
   minimum; an amount, counted as its place counts it.
5. **What a firing holds.** Each firing is a reason of its own: the
   net, the subnet, the token, the amount it reads, or a net that a
   token carries. A net that would enter comes before a net that would
   leave.

A transition function's write into a net that it took follows the same
order (`nets-inside-nets.md` 15).

**What a reason leaves out.** A reason leaves out only the reasons that
it makes meaningless:

- A token that the place does not hold has no reader. Its removal
  breaks no minimum, and neither does a take of more tokens than the
  place holds.
- A token of another type is reported for its type alone, whatever it
  carries.

**A reason that applies many times.** Each case is reported in the
fields. The words name the first three cases and say how many more
there are.

**Designer's functions.** A refused write asks a designer's function
nothing that an accepted write would not ask, and asks nothing twice.

### 3. Ids and positions of written tokens

Each token that is put in is new. It has a new id, and it is the newest
token of its place. A replacement keeps the id and the position of the
token it replaces.

### 4. Tokens that cannot be written

These tokens cannot be taken out, removed or replaced:

- a token that a firing took or reads, while that firing is reserved,
  in flight or between tries;
- a token whose net has such a firing, in it or in a net inside it;
- a token that an abandoned function keeps.

**Setting all of a place's tokens.** A set is refused while any such
token is in the place. A token that a firing took is not in the place,
so it does not stop a set. The set leaves it out: if the firing that
took it fails, the token comes back beside the new tokens.

What a firing took of an amount is treated in the same way. It stays
out beside a number that is set, and comes back, added to that number,
if the firing fails.

### 5. Capacity and minimum

A write is refused if it would take a place over its capacity, or would
leave fewer tokens than before and fewer than the place's minimum
(`places.md`).

## Parameters, switches and controls

### 6. Parameters and switches

A caller can set the parameters of a net. Each is set to a value of the
kind that the parameter was declared or built with.

A caller can switch a net's transitions on and off. A transition that
is switched off is not enabled. A transition can also be switched off
by a failure of its firing (`firing.md` 28).

A transition function sets no parameter and no switch.

**A parameter is data.** A parameter's value is written into a save and
read back as itself. The library checks this when the parameter is
declared and at every set.

- A live thing, such as a connection, is not a parameter's value. A
  transition function makes it from details that are held in
  parameters.
- A secret is not a parameter's value, because a parameter is saved and
  shown.

### 7. Controls

A net can declare controls. A control's function is handed the value
that was pressed, and the net. It can read anything, it changes
nothing, and it gives one command or none.

**A press that is refused.** A press whose value its control cannot
have is refused, and the function is not asked. Such a press is:

- any value, for a button;
- no value, for any control that is not a button;
- a value of another kind than the control takes;
- a number outside a slider's range;
- an option that a select does not list.

**The twelve commands.**

1. Put tokens into a place.
2. Set all of a place's tokens.
3. Remove a token by its id.
4. Replace a token.
5. Switch a transition on or off.
6. Set a parameter.
7. Fire a transition.
8. Launch a reservation: the oldest of a transition, or one named by
   its firing's id.
9. Cancel a reservation, named in the same way, or cancel a firing
   between tries by its id (`firing.md` 26).
10. Add an amount to a quantitative place.
11. Remove an amount from a quantitative place.
12. Set the number of a quantitative place.

**How a command is applied.** A command is applied as a whole or
refused as a whole, as the same action by the program is. There is one
difference: a control is inside its net. So what a control writes lands
at any place, even if a net around it is encapsulated.

- If a control's function fails, nothing is applied, and whoever
  pressed the control gets the error.
- An inline firing that a fire command or a launch command makes has
  landed, or is between tries, before the next command is applied.

## Observers

### 8. An observer

An observer that is attached to a net is called once for every event
from then on, in order. It is called within the call that makes the
change, and on that call's thread.

- What a firing does is reported on the thread that lands the firing,
  never on the thread of its transition function.
- An observer is called for the nets inside too, unless the program
  says otherwise. A net that arrives inside is reported as it stands.

**An observer changes nothing.** An observer cannot change any net of
the tree that it is told about. A change that is made from inside its
call, to that net or to any net of its tree, is refused, as a change
made from inside a guard is. Nothing changes.

Something that an observer starts for later, such as a task or a
command sent to a run, is the program's own action.

### 9. An observer that fails

If an observer fails, the change that it was told about stands, and
every other observer is still called. By default the net then carries
on.

A load is complete, in the net and in every net inside it, before any
observer is told about it.

## Saving, loading and duplicating

### 10. What a save holds

A save of a net holds:

- its marking;
- its parameters;
- which of its transitions are switched on;
- for each subnet place and each place that holds nets, whether its
  nets are autonomous or driven;
- the landed count and the failed count of each transition;
- the highest firing number that the net has given (rule 12).

**Templates.** A net that was built from a registered template also
saves the template's name. It saves what it was built with too, if a
parameter has changed since.

- A net that no template built is brought back by building it again and
  loading the save into it.
- A net inside a token or a subnet place is saved within the net that
  holds it, and is restored through its template. So the library
  refuses to save a net that holds a net which no template built. It
  also refuses to restore a form that names no template.

**What a net was built with.** A net built from a template keeps the
value that each parameter had when its build returned. These values are
what the net was built with.

- Setting a parameter changes the parameter's value. It never changes
  what the net was built with, and it never changes the net's shape.
- If a template sets a parameter on the net that it has built, that is
  a change made since.

**What a saved form says its net was built with.** A saved form says
this in its `built_with`, which gives every parameter that the net
declares. If the form gives no `built_with`, its `params` say it.

- **A net built for a form.** A net is built for a form by a restore,
  by an inject, or for a token that carries it. Its template builds it
  with exactly the values that the form says. The parameters that the
  form gives are then set.
- **The net that a form ends in.** This is the net built for the form,
  or a net that lives. A subnet, which the net around it builds, is
  such a net too. The net must have been built with what the form says.
  If it was not, the form was saved from a net built otherwise, and it
  is refused.
- **A net that lives and that no template built** is held only to a
  `built_with` that the form gives. It is not held to the form's
  `params`.
- **A form that names no template and gives no `built_with`** does not
  say what its net was built with. It loads into a net of a template
  only if the form's parameters are what that net was built with. The
  refusal says so.

This guarantees that a net comes back with the shape and the values
that it had, or not at all. A template that builds otherwise than with
the values it is handed, or that works a parameter out as it builds,
cannot restore its nets.

**A token that would be read back as another.** A token whose saved
form would be read back as another token is not saved. The save is
refused, and the refusal names the token.

The library reads each token's saved form back as it writes the save.
What is read back must be of the same class or variant as the token,
at every depth, and must be written again as the same JSON. Otherwise
the token would be read back as another.

Such a token is not given out as JSON in any other way either. A look
at the token and a query give no JSON for it.

### 11. A save holds only landed work

A save holds only landed work.

- A token that a firing took, while that firing is reserved, in flight
  or between tries, is written in its place, at the position it had
  among the other tokens. The nets that it carries are written as they
  were before the firing wrote into them.
- The firing itself is not saved. After a restore its tokens are free,
  and its transition can fire again.
- A quantitative place is written as its number, including what such
  firings took.

**How a token is written.** A token is written as its type is:

| The type | Written as |
| --- | --- |
| an optional | `null`, or its value |
| a list | an array of its elements |
| a dict keyed by text | an object |
| a literal of texts | its text |
| a named alias | the type that it names |
| one of several types, two or more of which are classes | a value of one of those classes: an object with one key, the class's name, such as `{"Refund": {"amount": 5}}`; any other value: the type that the value is |
| one of several types, at most one of which is a class | the type that the value is |

**A place of several classes.** If a type is one of several types, and
two or more of them are classes, a value of one of those classes is
written under its class's name.

- The name is written whatever fields the classes have. So the form of
  a place's tokens does not change when a field is added to a class or
  removed from one.
- Such a value is read only in this form. An object without the name is
  refused, and the refusal gives the names that it could have.
- This holds wherever the type stands: as the type of the place, as the
  element of a list, as a value of a dict keyed by text, or as a field
  of a class.
- A parameter's value of such a type is written in the same way
  (rule 6).

### 12. Counts and firing numbers after a restore

**Counts.** A restored net counts the sum of its landed and failed
counts as both its reserved count and its launched count.

**Firing numbers.** A save keeps the highest firing number that its net
has given. Each net inside keeps its own. A restored net numbers its
next firing one more than that number.

A saved form that does not give the number is restored as if it gave
the sum of its landed and failed counts. A saved form whose number is
less than that sum is malformed (rule 13).

This guarantees that no number names two firings (`firing.md` 6). A
firing that was under way when the save was made is not in the restored
net, and its number is never given again.

**A net that lives.** A net that lives and is loaded from a save
numbers its next firing with the larger of two numbers: its own next
number, and one more than the number that the save keeps. Each subnet
that the save lists does the same with its own numbers.

A save holds no note (`firing.md` 12).

### 13. A load

A load replaces the whole marking. A place that the load does not list
is emptied. Each token gets a new id. If any part of the load is
refused, the load changes nothing.

**When a load is refused because of firings.** A load is refused while
a firing is reserved, in flight or between tries in the net or in any
net inside it. A token that an abandoned function keeps holds back a
load only of the nets that the token carries
(`nets-inside-nets.md` 20).

**A refused load reports every reason,** in the order of rule 2. The
reasons of a subnet are reported within the load of the net around it,
and name its subnet place.

- **These faults are reported as a group, with no reason of another
  kind.** All of them are reported at once. They are:
  - what the form names that the net or a subnet lacks. A key that no
    saved form has is one of these;
  - what the form leaves out;
  - a form saved from another template, or from a net built otherwise.

  If a number is left out, every entry that belongs to the other kind
  of place is reported in this group too.
- A malformed part of the form is a reason of the second step.
- A subnet that has no saved form is a reason of the third step.
- The capacity is counted over the tokens given alone.
- Each firing that holds the net, or that is under way in it, is a
  reason of its own.

**What a saved form must give.** A saved form never takes a value from
the template, because the template may have changed since the save. So
a saved form gives:

- its marking;
- every parameter that the net declares;
- the switch of every transition;
- for every subnet place and every place that holds nets, whether its
  nets are autonomous or driven;
- the number of every quantitative place;
- an entry for every subnet place, which gives the subnet's template
  too.

A `built_with` that the form gives is checked as its parameters are.

Any other place that the form leaves out loads empty. A transition that
the form's counts leave out has counted no firings.

**A marking alone.** A marking alone gives no parameter and no switch,
and does not say which nets are driven.

- It must give the number of every quantitative place, those in each
  subnet included, because a number has no empty value. A marking that
  leaves a number out is refused.
- It can leave out a subnet place only if the subnet has no
  quantitative place at any depth. The places of that subnet are then
  emptied, and nothing else there changes.

**Templates.** A saved form that names a template loads into a net of
that template, or into a net that no template built. A saved form that
names no template loads into any net.

**Round robin and turns.** A load of a saved form starts the round
robin and the turns afresh, in each net for which it gives a form.

### 14. Limits and encapsulation during a load

A load restores a marking that is below a minimum. It never restores a
marking that is over a capacity.

A load into a net inside an encapsulated net is refused. Load the net
around it as a whole instead.

### 15. A duplicate

A duplicate is what a save and a restore would give, in a new net. It
has:

- the same marking, each token with the id that a restore gives it;
- the same parameters, and the same values that it was built with;
- the same switches, and the same nets autonomous and driven;
- the same landed and failed counts, with their sum counted as reserved
  and launched.

The nets inside it are duplicated in the same way.

In the duplicate:

- no observer of the original observes it;
- it numbers its firings on as a restored net does (rule 12);
- its round robin, its turns and its waits start afresh;
- it uses a copy of the original's clock;
- a firing that is reserved, in flight or between tries in the original
  does not exist. The tokens of that firing are in their places.
