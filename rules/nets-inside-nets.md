# Nets inside nets

## Two ways to hold a net

### 1. A place that holds nets

A place can be declared to hold nets. Each of its tokens then carries
any number of nets, each under a name. A token that is itself a net
carries itself, under the empty name.

**Autonomous and driven.** A place that holds nets declares whether its
nets are autonomous or driven. They are autonomous unless the place
declares otherwise.

- An autonomous net fires on its own, in the turns of rule 23 and in
  every run of a net around it.
- A driven net fires only when the program fires it (rule 22).

The program can change this while the net lives, as it can set a
parameter there (`from-outside.md` 6). A save keeps it
(`from-outside.md` 10).

### 2. A subnet place

A subnet place holds one net, its subnet, for the whole life of the net
around it. A subnet place holds no tokens, and declares no capacity and
no minimum. It declares whether its subnet is autonomous or driven, as a
place that holds nets does (rule 1).

### 3. A net inside is a net of its own

A net inside another net is a net of its own. It has its own marking,
its own token ids and its own parameters.

A transition of the inner net may leave its real-time limit, its tries,
its wait between tries or its switch-off undeclared. It then takes them
from its own net only, never from a net around it (`firing.md` 17, 24).

A net and every net inside it use one clock (`time.md`).

## Ports

### 4. Ports

A net can mark some of its places as ports. Tokens pass between the net
and the outside at its ports.

### 5. Reaching a subnet through its ports

The net around a subnet changes the subnet only at its ports. An arc
names a port by the subnet place and the port's name. The arc acts at
the port as it would at a place of its own net.

**A firing at a port holds the subnet.** A firing that has an arc on a
port holds the subnet while the firing is reserved, in flight or
between tries (`firing.md` 26). An inhibitor arc does not hold it.
While the subnet is held:

- the subnet fires nothing;
- nothing from outside changes the subnet or a net inside it. A write,
  a setting, a fire, a step, a run, a launch, a cancel, a catch-up, a
  control's press and a load there are refused until that firing ends.

**Reading the whole subnet.** A read arc can name a subnet place without
a port. The arc then reads the subnet itself, as a read arc at a place
of nets reads a token that carries one net. Its filter can ask for the
keys `quiescent` and `completed` of the subnet (rules 24 and 25). The
arc always reads exactly one net, so it declares no number. Every other
kind of arc must name a port.

**What the reading firing holds.** A firing that reads the subnet holds
it while the firing is reserved, in flight or between tries. Until that
firing ends, only the firing itself can change the subnet or a net
inside it, at any depth:

- nothing from outside changes them, as for a firing at a port;
- no other firing takes a token from a port of the subnet or puts one
  there;
- nothing there launches, lands or fails. A firing that is reserved
  there stays reserved. A firing that is between tries there launches no
  try. If its next try or its deadline comes due meanwhile, the library
  acts on it once the subnet is let go.

So what the firing read is still true when it lands, except for what the
firing itself has changed at the ports.

**What a reading transition waits for.** A transition that reads the
subnet waits while:

- a firing is in flight in the subnet, or in a net inside it, at any
  depth. The library holds the subnet still for the waiting transition,
  as rule 21 says for a carried net;
- another firing that takes from a port of the subnet, or puts into one,
  is reserved, in flight or between tries.

It does not wait for a firing that is only reserved or between tries in
the subnet, because that firing changes nothing while the subnet is
read.

Several firings can read the subnet at the same time. A firing that only
reads at a port, and an inhibitor arc on a port, can go on beside them.

**Reading the subnet and using its ports.** A transition that reads the
subnet can also take from its ports and put into them. The filter of the
read arc is judged before the firing takes anything. Such a transition
also waits until no other firing reads the subnet, because it would
change what the other firing has read. While its firing is under way, no
other firing reads the subnet.

**Drawn:** a read arc on the whole subnet ends at the head of the
subnet's box, where its name is.

**The subnet does not hold the net around.** A firing in the subnet
holds nothing back in the net around. A transition with an arc on a
port waits only for something that it needs there and that is in use: a
token in use (`enabling.md` 8), or an amount that is being read
(`quantitative-places.md` 32).

### 6. The tokens of a port

A port keeps one set of tokens, whichever net puts a token there. The
tokens have ids of the subnet. A token that is passed on through a port
into another net takes an id of that net.

**Drawn:**

- In the drawing of its own net, a port has one dotted outline.
- A subnet place is one rounded box, headed by its name. It has a cell
  for each port, which gives the port's name, and the port's count
  where tokens are shown.
- An arc on a port ends at the port's cell.

## Encapsulated and exposed nets

### 7. Encapsulated and exposed

A net is encapsulated unless its definition declares it exposed. From
outside, an encapsulated net can be written only at its ports. An
exposed net can be written at any place.

### 8. Outside and inside

Outside a net are:

- the transition functions and the controls of the nets around it;
- the program and its drivers;
- a runner's requests.

Inside a net are its own transitions, its own controls, and the tokens
that its definition starts it with.

### 9. An encapsulated net shields the nets inside it

An encapsulated net shields the nets inside it, at any depth. The
program and a runner cannot write to any place of those nets, ports
included. They cannot load a marking into one of those nets alone.
These are allowed only if every net around is exposed.

A marking that is loaded into the net around, as a whole, sets the
markings of the nets inside it too.

### 10. What the program may do to any net

The program may set a parameter or a switch of every net, and may fire
or step every net, whether the net is encapsulated or not.

A transition function does none of these to a net that it holds,
whether that net is exposed or not.

**Drawn:** in the drawing of an exposed net, each place that is neither
a port nor a subnet place has a dashed outline.

## A transition function's reach

### 11. The reach

A transition function changes a net carried by a token only through an
input arc that takes the token, and only at the places that the arc
names in its reach. The reach names every place where the function puts
a token, removes a token, or moves a taken token in.

- An encapsulated net is reached only at its ports.
- An exposed net is reached at any place that it declares.
- Reading needs no reach.

### 12. A reach entry

A reach entry is the name of a place. It can also say what the function
puts there and what it removes. Both are tokens: an entry reaches no
quantitative place (rule 19).

- **A name alone** lets the function put any number of new tokens
  there, and remove none.
- **What the function puts** is declared in the words of an output arc
  (`arcs.md` 17, 18). There is one difference: a least alone has a most
  of any, or a most of as many as the arc that it passes on took.
- **Passing on.** An entry can pass on the tokens of a named input arc.
  It passes on all of them unless it says otherwise. The function moves
  those tokens to the entry's place.
- **What the function removes** is an exact number of 1 or more; or a
  least, which is 0 unless given, with a most of 1 or more, or of any.
  A least alone has a most of any.
- An entry with a removal and no put puts nothing. An entry with no
  removal removes nothing.

### 13. An entry's numbers are for each net

The numbers of an entry count what the function puts and removes in
each net that is taken.

### 14. Reaches refused when the net is built

When the net is built, the library refuses:

- a reach on an arc that does not take;
- a reach on a place that is not declared to hold nets;
- a place named twice;
- anything that an output arc may not declare (`arcs.md` 22), a most of
  0 included. A least alone is allowed here (rule 12);
- an exact removal together with a range;
- an exact removal below 1, or a most below 1;
- a least below 0;
- a least above its most;
- a removal that follows an input arc;
- an entry whose number follows an input arc, or an entry that passes
  on, if the arc with the reach takes anything other than exactly one
  token.

### 15. Changes that are refused as they are made

The library refuses each of the following changes at the moment the
transition function makes it. The refusal fails the firing's try,
whatever the function does with the refusal. If the firing has tries
left, it tries again (`firing.md` 25).

- A change at a place that the reach does not name, or that the net
  does not have.
- A put of a token that is not of its place's type, or whose key cannot
  be read (`nets-and-tokens.md` 12).
- A put of a token that carries a net which may not enter (rule 19), or
  that carries two nets with the same name.
- A put beyond the most of its entry, or at an entry that puts nothing.
- A removal beyond the most of its entry, or at an entry that removes
  nothing.
- A removal of a token that the place does not hold.
- A removal of a token that a firing of that net holds.
- A removal of a token whose net has a firing that is reserved, in
  flight or between tries, at any depth.
- A removal of a token that the function has removed already.

**A write refused for several reasons.** Such a write reports all its
reasons as one failure, in the order of the steps of
`from-outside.md` 2:

- **First step, reported alone:** the firing has ended; the net is one
  that the firing only reads; the net is inside the net that the firing
  took; or the write is a replacement.
- **Third step:** what the reach does not allow. These reasons come
  after the reason that a place is not a port. A place that the reach
  does not name is reported; otherwise a put beyond the entry's most,
  and then a removal beyond the entry's most.
- **Fourth step:** a token that the function has removed already.

The firing keeps the first write that was refused as its failure.

**If the firing then ends for another reason.** If the firing's
real-time limit, its deadline or a cancel then ends the firing, that is
the firing's failure. The refusal is reported after it
(`firing.md` 20).

### 16. What is checked when the firing lands

A firing fails as it lands if, for any entry, its transition function:

- put or removed fewer tokens than the entry's least;
- put or removed a number other than the entry's exact count;
- put a new token at an entry that passes on;
- put a passed-on token at an entry that does not pass on.

### 17. Writes land with the firing

What a transition function writes into a carried net lands with its
firing. The writes and the firing's outputs land together or not at
all. A failed firing leaves the carried net as it was.

### 18. A token is taken only if its nets have room

A firing takes a token only if each net that the token carries meets
both of these conditions, for each entry of the reach:

- **Room.** At a place with a capacity, the net has room for the
  entry's most minus the least that the entry removes, and never less
  than 0. The firing reserves that room when it takes the token. So a
  function that removes first can swap a token at a full place.
- **Tokens to remove.** At the entry's place, with or without a
  capacity, the net holds at least as many tokens as the least that the
  entry removes. A token that a firing of that net holds is not
  counted.

A token whose nets do not meet these conditions is passed over, like a
token that the arc's filter refuses.

If the entry's number follows an arc of all, that arc takes no more
than the room in the net of the token taken, plus the least that the
entry removes.

### 19. A net that is refused as it arrives

A net can arrive in a place by any path, the initial marking included.
The net is refused if an arc that takes from that place reaches a place
of the net that is either of these:

- **A place with a capacity,** if the reach entry declares no most for
  what the transition function puts there.
- **A quantitative place,** whatever the entry says. No transition
  function changes an amount in a net that it took
  (`quantitative-places.md` 19).

Whatever is meant to change an amount in a carried net is put at
another place of that net, as a token.

At a subnet's port, the arcs of both nets count.

**Drawn:**

- The place that holds the nets has a cell for each place that a reach
  of an arc at it names, in the order in which the places are first
  named. This is like a subnet place, which has a cell for each port.
  A port that is reached in this way holds the cells under its name.
- Each entry is drawn as an arrow from the transition into its cell,
  for what the function puts, and an arrow out of the cell to the
  transition, for what the function removes.
- Each arrow writes its number at the cell, as an arc with the same
  numbers would: nothing for exactly one, `0..any` for a put of any
  number.
- An entry that passes on writes `passes on bus` on the arrow into the
  cell.
- The arc that takes the token is drawn like any other arc.

## Readers, holders and turns

### 20. A firing holds the nets of its tokens

**Reading.** A transition function that only reads a token can only
read the nets that the token carries. No transition function fires or
steps a net that its firing took or read. A carried net does not run
while a firing reads its token.

**While a firing holds a token.** A firing holds a token while it is
reserved, in flight or between tries and has taken or reads the token.
An abandoned function that keeps the token also holds it
(`firing.md` 18). While a token is held, nothing except the firing's
own transition function changes the nets that the token carries, at any
depth:

- a write, a setting, a fire, a launch, a cancel, a catch-up, a
  control's press and a load there are refused;
- nothing there launches, lands or fails.

This affects work in a held net as follows:

- **A function that was running there when the token was taken**
  (`enabling.md` 8) runs on. What it returned is kept, together with
  the moment at which it returned. Its limits are checked against that
  moment. Its thread stays counted (`firing.md` 15).
- **A run that is going on in a held net** launches nothing until the
  net is let go. This holds for a net held in this way and for a net
  held at a port (rule 5). The run waits for the net to be let go if it
  has something to launch or a firing in flight. In a net held at a
  port, a firing in flight does land. On a clock that stands still, a
  run whose net is held only by firings between tries does not wait
  for them: `time.md` 26 says what it does.
- **A firing there that is due to fail** fails at the first call that
  lands after the token is let go. This is a firing that is past its
  deadline, between tries or in flight; a firing that is past its
  real-time limit; and a firing whose cancel was asked
  (`firing.md` 23). A firing that is past a limit says when the limit
  passed, and which firing held its net.

**When the firing that holds the token ends.**

- **It fails.** A firing that took such a token and fails puts the
  token back. The work inside lands there.
- **It lands.** A net with work in it has then moved, together with
  its work, because its token was passed on (`enabling.md` 8). Each
  firing in the net lands, or goes on to its next try, in that net at
  the place where the token now is. The launch of such a firing was
  reported at the old place, and its landing is reported at the new
  place. From then on, the net is autonomous or driven as the new place
  declares, and has its turns there.

**An arc that cancels what is reserved.** When a firing whose arc
cancels what is reserved lands, every firing that is reserved or
between tries in the nets of the tokens that the arc took, at any
depth, is cancelled. This happens before the landing is reported, and
whether those tokens are consumed or passed on. A firing that fails
cancels nothing.

### 21. Holding a net still

A transition cannot consume a token while a firing is in flight in
the net that the token carries, or in a net inside it: a transition
function is running there (`enabling.md` 8).

So that the transition does not wait for ever, the library holds the
carried net still. A net that is held still lets its running
transition functions finish and launches nothing new. It refuses a
fire, a step, a run and the launch of a reservation. It does not
refuse a cancel or a write.

**When holds are up to date.** Holds are applied and released, as set
out below, by the state of the net at two moments of a step or of a
fire with no transition named:

- as it makes its first offer, before its first launch;
- as it ends, after its last launch.

A round of a run does the same as a step here. A step that a limit on
launches ends is no exception. If a step or fire ends in a failure,
the holds stay as they were at its first offer.

**A function that fails as a step ends.** When checking holds after
the last launch, the library asks a designer's function only if its
answer is needed to determine a hold. It goes through the transitions
that have an arc at a place that holds nets, in the order in which the
net declares them, and it stops at the first failure. The step or fire
then fails immediately, even though it has already launched or
reserved one or more firings. The usual rules for a failed call apply
(`firing.md` 2).

This rule fixes which nets are held and which failure a step gives.
It does not fix how the library works them out. Any way that gives
the same holds and the same failures is allowed.

**How holds are applied and released.** At each of the two moments, a
hold is applied for each firable transition that waits for such a
token. The transition then holds still:

- the nets carried by the tokens of its binding;
- the nets carried by every token that a filter over all would be
  handed, for each of its arcs that take all.

At each of the two moments, a hold is released once the transition:

- is offered to the selector; or
- is no longer firable; or
- waits only for firings that are reserved.

A hold is applied or released at these moments only. A fire by name
in the net around neither applies nor releases one.

### 22. Where a fire, a step and a run fire

**A fire with no transition named** chooses one transition anywhere in
the tree, except in driven nets and the nets inside them, and fires it.
The rules for reserving, launching and waiting are the same in whichever
net the transition is (`firing.md` 1, 2 and 27).

**A step** launches only the net's own transitions.

**A run** fires in its net and in every net inside it, with four
exceptions. In a net where it does not fire, what it still does depends
on the reason:

| The run does not fire in | What it still does there |
| --- | --- |
| driven nets, and the nets inside them | it lands, and launches the tries due, as it does where it fires (`firing.md` 4, 27) |
| a subnet while a firing has an arc on one of its ports (rule 5) | it lands, and launches no try until the hold ends (`firing.md` 27) |
| a net that is held still (rule 21) | it lands, and launches no try until the hold ends (`firing.md` 27) |
| the nets of tokens that a firing took or reads | it neither lands nor launches until the token is let go (rule 20) |

A run on a net inside also launches the tries due in the nets around it
(`firing.md` 2). While a firing around it holds its net, the run wakes
when that firing's next try is due. A firing around it that fails does
not end the run.

### 23. Turns

**One round per level.** Each net has its own round, in which it
shares turns with the autonomous nets directly inside it. The net
itself and those nets are the members of the round.

The order of turns is determined as follows:

1. The net itself comes first.
2. Places are visited in the order in which they are declared.
3. Within each place, tokens are visited oldest first.
4. If a token carries several nets, they are visited in the order
   the token gives them.

A fire that leaves the choice to the net, and a run that fires one
firing at a time, follow this order.

When the net itself receives a turn, it fires one of its own
transitions. When a net inside receives a turn, it uses its own round
to decide whether to fire one of its own transitions or pass the turn
to a net inside it. The same rule applies at every depth.

**Who is passed over.** The net itself is passed over if it cannot
currently launch or reserve a firing of any of its own transitions. A
net inside is passed over if neither it nor any autonomous net inside
it, at any depth, can currently launch or reserve a firing.

A firing cannot currently be launched if it waits for a thread or for
its time, or if its net is held (rules 5, 20 and 21).

A member that is passed over keeps its place in the round.

**Where a round resumes.** Each round resumes with the member
following the one that last took a turn.

The round begins with the net itself if:

- no member has yet taken a turn; or
- the member that last took a turn has left the round.

**What counts as a turn.** A member has taken its turn once a
firing is launched or reserved, either in the member itself or in
a net to which the turn was passed. The turn is used even if the
firing fails, or ends with an exception that no firing catches
(`in-python.md` 22).

A step and a fire that names its transition take no turn.

**In a concurrent run.** A round of a concurrent run (`firing.md` 4)
launches as many firings as it can. It therefore gives every member of
a net's round a turn, in the same order, beginning with the member at
which the net's round resumes.

- The net itself uses its turn to launch a maximal step of its own
  transitions.
- A net inside uses its turn to give each member of its own round a
  turn in the same way.
- A member that can launch and reserve nothing is passed over.
- Once every member has been visited, the run visits them all again,
  until a visit to all of them launches and reserves nothing.

The net's round then resumes with the member following the one that
last launched or reserved a firing.

A net keeps one record of the member that last took a turn. A fire that
leaves the choice to the net and both kinds of run all continue from
that record.

## Outstanding work

### 24. The key `quiescent`

Every place declared to hold nets gives each of its tokens a key named
`quiescent`, which is true or false.

The name is reserved by the library. If the designer declares a key of
the same name on such a place, the library refuses to build the net.

**What it means.** The key is true when every net carried by the token
is quiescent.

A net is quiescent when both of the following hold in the net itself
and in every net inside it, at every depth:

- no transition is enabled;
- no firing is under way.

A firing is under way if any of the following applies:

- it is in flight;
- it is reserved;
- it is between tries;
- a function it abandoned is still running.

An enabled timed transition prevents its net from being quiescent,
even if it is not yet due. A transition that is switched off is not
enabled.

**Nets in driven places.** A driven place is one whose nets are driven
(rule 1). Only the program fires transitions in a net in a driven place,
or in any net inside it. When determining quiescence, the library
therefore ignores enabled transitions in those nets. It still counts any
firings under way there.

The key of a token is judged from the place in which the token stands
and the places deeper down. A driven place further out changes nothing.

**Quiescence and completion.** A quiescent net has not necessarily
reached its goal. A net that is stuck because it lacks a required token
can also be quiescent. Rule 25 says when a net is completed.

**When the key is worked out.** The library works the key out only when
it is read by an arc filter, a query or a reader of the net's state.

The net's state includes the key only for places where an arc of the
net filters on it.

**External state.** If the value of the key depends on a transition
that reads external state, the library works it out again in each piece
of work that reads the key (`nets-and-tokens.md` 14).

**When a designer's function fails.** If a guard, filter or binding
function fails while the library is determining whether a transition is
enabled, and its answer is needed to determine quiescence, the key is
false.

Reading the key does not raise the error. A fire, step or run that
encounters the failure reports it in the usual way. When the library
says why a transition is not enabled, and the reason is a key that is
false because of such a failure, it names the failure.

The library names the failure only if the key would otherwise be true.
If another transition that counts is enabled, or a firing is under way,
the key is false whatever the function would have answered.

### 25. Completion criteria and the key `completed`

A net can declare completion criteria. They say what some of its places
hold when the net has reached its goal. The declaration is optional.

**A criterion.** Each criterion names one place of the net, or a port of
one of its subnets. It declares `at least`, `at most` or both, for the
number of tokens in the place or, at a quantitative place, for the
amount. `at most` 0 says that the place is empty.

A criterion on a place that holds tokens can have a filter. It then
counts only the tokens that the filter accepts, so `at most` 0 says that
the place holds no such token, even if other tokens remain. Several
criteria can name the same place.

A place that no criterion names has no effect on completion. The nets
inside have no effect either, unless the filter of a criterion asks for
one of their keys.

**When a net is completed.** A net is completed while it has declared
completion criteria and all of them are met. The criteria use the three
counts of `places.md` 4:

- `at least` is met if the tokens present are enough on their own.
- `at most` is met if the tokens present, out and coming, added up, are
  not more than it allows. A token that is coming cannot be shown to a
  filter yet, so it counts as if the filter accepted it.

A quantitative place counts the same three things as amounts
(`quantitative-places.md` 23).

A token that a firing only reads is still present. A transition that is
enabled changes no count until a firing of it is reserved or launched.

Completion does not last. If the net changes so that a criterion is no
longer met, the net is no longer completed.

**Completed and quiescent.** The two are independent. A completed net
can have work outstanding, and a quiescent net need not be completed.
Declaring criteria does not stop the net or restrict what can be done
with a token that carries it. A transition that needs a completed net
filters on the key.

**The key.** Every place declared to hold nets gives each of its tokens
a key named `completed`:

| The nets that the token carries | The key |
| --- | --- |
| at least one declares criteria, and every one that does is completed | true |
| at least one that declares criteria is not completed | false |
| none declares criteria | absent (`nets-and-tokens.md` 10) |

An absent key is equal to neither true nor false. If a filter needs the
key and it is absent, the library says so where it tells why the
transition is not enabled: the token's nets declare no completion
criteria.

What rule 24 says about the reserved name, about when the key is worked
out and about external state holds for this key too. If the filter of a
criterion fails, the key is false, and the library names the failure as
rule 24 describes.

The program can also ask any net directly whether it is completed. For
a net without criteria, the answer is that it declares none.

**Refused when the net is built.** A criterion is refused if:

- it names neither a place of the net nor a port of one of its subnets;
- it declares neither `at least` nor `at most`;
- its `at least` is above its `at most`.

**Drawn:** at each place that a criterion names, what it declares, as
`completed: at least 4` or `completed: at most 0`.
