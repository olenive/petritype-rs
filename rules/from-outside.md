# From outside a firing

What a program, its drivers or a runner may do to a net between and
beside its firings. Firing it is in `firing.md`.

## Writes

1. The program may put tokens into a place, take its oldest tokens out,
   remove a token by its id, replace one, or set all of a place's
   tokens, where the rules of encapsulated nets allow
   (`nets-inside-nets.md`).

   At a quantitative place it may add an amount, remove one or set the
   number, under the same rules (`quantitative-places.md`).
2. A write is checked whole before anything changes: a refused write
   changes nothing.

   A refused write tells every reason that holds as it is asked, each
   once, and the first leads: the refusal is of its kind, and the others
   follow as `also`, in the words, the fields and on the wire. The
   reasons come in this order, from what never changes to what soon
   does:

   1. the caller may change nothing there, which goes first, or what
      is named does not exist: told alone;
   2. what is given cannot stand in the place: each token's type, then
      each key, then the nets it carries; a parameter's value of another
      kind, or that is no data, or else each arc whose limits it
      contradicts (`arcs.md` 6); an amount that is no number of its
      place's kind, that is not above 0 where it is added or removed, or
      that its place's absolute tolerance covers, the last told in place
      of step 4 and of the amount being read;
   3. the net's definition does not let the write in: a place that is
      no port, then each encapsulated net around, the nearest first;
   4. the place as it stands: a token it does not hold, its capacity,
      counted over every token given, its minimum, an amount counted
      as its place counts it;
   5. what a firing holds, each firing a reason of its own: the net,
      the subnet, the token, the amount it reads, or a net a token
      carries, one that would enter before one that would leave.

   A transition function's write into a net it took goes by the same
   order (`nets-inside-nets.md` 15).

   A reason leaves out only what it makes meaningless: a token the
   place does not hold has no reader, and its removal, or a take of
   more than the place holds, breaks no minimum; a token of another
   type is told for its type alone, whatever it carries. Where one
   reason holds many times, each is told in the fields, and the words
   name the first three and how many more. A refused write asks a
   designer's function nothing an accepted one would not, and nothing
   twice.
3. Each token put in is new, with a new id, the newest of its place. A
   replacement keeps the token's id and its position.
4. These tokens cannot be taken out, removed or replaced:
   - one a firing reserved, in flight or between tries took or reads;
   - one whose net has such a firing, in it or in a net inside it;
   - one an abandoned function keeps.

   A set of a place's tokens is refused while any such token is there.
   It leaves out those such a firing took from the place; if that firing
   fails they come back beside the new ones. What a firing took of an
   amount stays out beside a number set, and comes back, added, if that
   firing fails.
5. A write that would take a place over its capacity, or leave fewer
   tokens than before and fewer than its minimum, is refused
   (`places.md`).

## Parameters, switches and controls

6. A caller may set a net's parameters, each to a value of the kind it
   was declared or built with, and switch its transitions on and off; a
   switched-off transition is not enabled. A transition function sets
   neither. A transition may also be switched off by a failure of its
   firing (`firing.md` 28).

   A parameter is data: its value is written into a save and read back
   as itself, which is checked as it is declared and at every set. A
   live thing, a connection say, is made by a transition function from
   details held in parameters. A secret is no parameter's value: a
   parameter is saved and shown.
7. A net may declare controls. A control's function is handed the value
   pressed and the net; it reads what it likes, changes nothing, and
   gives one command or none. A press whose value its control cannot
   have is refused, and the function is not asked: any value for a
   button, none for another kind, one of another kind, a number outside
   a slider's range, an option a select does not list. The twelve
   commands:
   1. put tokens into a place;
   2. set all of a place's tokens;
   3. remove a token by its id;
   4. replace a token;
   5. switch a transition on or off;
   6. set a parameter;
   7. fire a transition;
   8. launch a reservation, the oldest of a transition or one by its
      firing's id;
   9. cancel a reservation, named the same way, or a firing between
      tries by its id (`firing.md` 26);
   10. add an amount to a quantitative place;
   11. remove an amount from one;
   12. set the number of one.

   A command is applied whole or refused whole, as the program's same
   act is, except that a control is inside its net, so what it writes
   lands at any place, also where a net around it is encapsulated. A
   control whose function fails applies nothing, and whoever pressed it
   gets the error. An inline firing that a fire or a launch command
   makes has landed, or waits between tries, before the next command is
   applied.

## Observers

8. An observer attached to a net is called once for every event from
   then on, in order, within the call that makes the change and on its
   thread. What a firing does is told on the thread that lands it, never
   on its transition function's. Unless told otherwise it is called for
   the nets inside too; a net that arrives inside is told as it stands.

   An observer changes no net of the tree it is told of: a change made
   from inside its call, to that net or to any net of its tree, is
   refused as one made from inside a guard is, and nothing changes. What
   it starts for later, a task or a command sent to a run, is the
   program's own.
9. An observer's failure leaves the change it was told of whole, and
   every other observer is called. By default the net then carries on.
   A load is whole, in the net and in every net inside it, before any
   observer is told of it.

## Saving, loading and duplicating

10. A net saves as its marking, its parameters, which transitions are
    switched on, the stepping rule of each subnet place and each place
    that holds nets, each transition's landed and failed counts, and the
    highest firing number it has given (rule 12).
    One built from a registered template saves the template's name too,
    and what it was built with where a parameter has changed since. A
    net that no template built is brought back by building it again and
    loading the save into it. A net inside a token or a subnet place is
    saved within it and restored through its template, so a save of a
    net that holds one no template built is refused, and so is a
    restore of a form that names no template.

    A net built from a template keeps the value each parameter had as
    its build returned: what it was built with. Setting a parameter
    changes its value, never what the net was built with nor its shape;
    what a template sets on the net it has built is a change made since.

    A saved form says what its net was built with: its `built_with`,
    every parameter the net declares, or its `params` where it gives
    none. A net built for a form, by a restore, an inject or for a token
    that carries it, is built by its template with exactly that, and the
    parameters the form gives are then set. The net a form ends in,
    built for it or one that lives, a subnet among them, which the net
    around it builds, must have been built with what the form says, or
    the form is one saved from a net built otherwise and is refused. A
    net that lives and that no template built is held only to a
    `built_with` the form gives, not to its `params`. A form that names
    no template and gives no `built_with` does not say what its net was
    built with: into a net of a template it loads only where its
    parameters are what that net was built with, and the refusal says
    so. So a net comes back with the shape and the values it had, or
    not at all: a template that builds otherwise than it is handed, or
    that works a parameter out as it builds, cannot restore its nets.

    A token whose saved form would be read as another is not saved: the
    save is refused, naming the token.
11. A save holds only landed work: a token a firing reserved, in flight
    or between tries took is written in its place, where it was among
    the others, and the nets it carries as they were before the firing
    wrote into them. The firing is not saved, so after a restore its
    tokens are free and its transition may fire again. A quantitative
    place is written as its number, with what such firings took in it.
    A token is written as its own type is: an optional as `null` or its
    value, a list as an array of its elements, a dict by text as an
    object, a literal of texts as its text, a named alias as the type it
    names, and one of several types as the one it is.
12. A restored net counts the sum of landed and failed as both reserved
    and launched. A save keeps the highest firing number its net has
    given, each net inside by its own, and the restored net numbers its
    next firing one more than that. So no number names two firings
    (`firing.md` 6): a firing under way when the save was made is not in
    the restored net, and its number is never given again. A net that
    lives, loaded from a save, numbers its next firing the larger of its
    own next number and one more than the number the save keeps, each
    subnet the save lists by its own. A save holds no note.
13. A load replaces the whole marking, a place not listed being emptied,
    each token with a new id, and changes nothing if any of it is
    refused. It is refused while a firing is reserved, in flight or
    between tries in the net or in any net inside it. A token an
    abandoned function keeps holds back a load only of the nets it
    carries (`nets-inside-nets.md` 20).

    A refused load tells every reason, in the order of rule 2, a
    subnet's within its outer load, naming its subnet place. What the
    form names that the net or a subnet lacks, a key that no saved form
    has among it, what it leaves out, and a form saved from another
    template or from a net built otherwise, are told alone, all of them
    at once; with a number left out, so is every entry that is of the
    other kind of place. A malformed part of the form is of the second
    step, a subnet that has no saved form of the third. The capacity
    counts the tokens given alone, and each firing that holds the net or
    is under way in it is a reason of its own.

    A saved form never takes a value from the template, which may have
    changed since the save: it gives its marking, every parameter the
    net declares, the switch of every transition, the stepping rule of
    every place that has one, the number of every quantitative place and
    an entry for every subnet place, which gives its template too; a
    `built_with` it gives is judged as its parameters are. Any other
    place it leaves out loads empty, and a transition its counts leave
    out has counted none. A marking alone gives no parameter, no switch
    and no stepping rule. It must give the number of every quantitative
    place, since a number has no empty, those in each subnet too: one
    that leaves a number out is refused. A subnet place it leaves out,
    whose subnet has no quantitative place at any depth, has its
    subnet's places emptied and nothing else changed.

    A saved form that names a template loads into a net of that
    template or of none, and one that names none into any net. A load
    of a saved form starts the round robin and the turns afresh, in
    each net it gives a form.
14. A load restores a marking below a minimum, never over a capacity. A
    load into a net inside an encapsulated net is refused; load the net
    around it as a whole.
15. A duplicate is what a save and a restore would give, in a new net:
    the same marking, each token with the id a restore gives it, the
    same parameters and what it was built with, switches, stepping
    rules, and landed and failed counts, their sum
    counted as reserved and launched. The nets inside it are duplicated
    alike. In the duplicate:
    - no observer of the original observes it;
    - it numbers its firings on from its landed and failed ones, as a
      restored net does (rule 12);
    - its round robin, its turns and its waits start afresh;
    - it goes by a copy of the original's clock;
    - a firing reserved, in flight or between tries in the original was
      never made: its tokens are in their places.
