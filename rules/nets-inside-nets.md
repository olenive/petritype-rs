# Nets inside nets

## Two ways to hold a net

1. A place may be declared to hold nets: each of its tokens carries any
   number of nets, each under a name; a token that is a net carries
   itself, under the empty name.
2. A subnet place holds one net, its subnet, for the whole life of the
   net around it. It holds no tokens and declares no capacity or
   minimum.
3. A net inside another is a net of its own, with its own marking, token
   ids and parameters. What its transitions leave undeclared of their
   real-time limit, tries, wait and switch-off they take from it alone
   (`firing.md` 17, 24). A net and every net inside it go by one clock
   (`time.md`).

## Ports

4. A net may mark some of its places as ports, where tokens pass between
   it and the outside.
5. The net around a subnet reaches it only at its ports. An arc names a
   port by the subnet place and the port's name, and acts there as on a
   place of its own net.

   While a firing with such an arc, other than an inhibitor arc, is
   reserved, in flight or between tries (`firing.md` 26), the subnet
   fires nothing and nothing from outside changes it or a net inside it:
   a write, a setting, a fire, a step, a run, a launch, a cancel, a
   catch-up, a control's press and a load there are refused until that
   firing ends. A firing in the subnet holds nothing back in the net
   around; a transition with an arc on a port waits only for a token it
   needs that is in use.
6. A port keeps one set of tokens, with the subnet's ids, whichever net
   puts one there. A token passed on through a port into another net
   takes an id of that net.

Drawn: in its own net's drawing a port has one dotted outline. A subnet
place is one rounded box headed by its name, with a cell per port giving
the port's name, and its count where tokens are shown; an arc on a port
ends at its cell.

## Encapsulated and exposed nets

7. A net is encapsulated unless its definition declares it exposed. From
   outside, an encapsulated net is written only at its ports, and an
   exposed one at any place.
8. Outside a net are the transition functions and controls of the nets
   around it, the program and its drivers, and a runner's requests.
   Inside are its own transitions, its own controls and the tokens its
   definition starts it with.
9. An encapsulated net shields the nets inside it, at any depth: the
   program and a runner write no place of theirs, ports included, and
   load no marking into them alone, unless every net around is exposed.
   A marking loaded into the net around, as a whole, sets theirs too.
10. The program may set a parameter or a switch of every net, and fire
    or step it, encapsulated or not. A transition function does none of
    these on a net it holds, exposed or not.

Drawn: in an exposed net's drawing, each place that is neither a port
nor a subnet place has a dashed outline.

## A transition function's reach

11. A transition function changes a net a token carries only through an
    input arc that takes the token, and only at the places that arc
    names in its reach: every place where the function puts a token,
    removes one, or moves a taken token in. An encapsulated net is
    reached only at its ports, an exposed one at any place it declares.
    Reading needs no reach.
12. A reach entry is a place's name, alone or with what the function
    puts there and what it removes, each of tokens: an entry reaches no
    quantitative place (rule 19).
    - A name alone lets the function put any number of new tokens there
      and remove none.
    - What it puts is given in an output arc's words (`arcs.md`), except
      that a least alone has a most of any, or of as many as the arc it
      passes on took. An entry may pass on the tokens of a named input
      arc, all unless it says otherwise, which the function moves there.
    - What it removes is an exact number of 1 or more, or a least, 0
      unless given, and a most of 1 or more or any, which a least alone
      has.
    - An entry with a removal and no put puts nothing; one with no
      removal removes nothing.
13. An entry's numbers count what the function puts and removes in each
    net taken.
14. Refused when the net is built:
    - a reach on an arc that does not take, or on a place not declared
      to hold nets;
    - a place named twice;
    - what an output arc may not declare (`arcs.md` 22), a most of 0
      among it; a least alone is allowed here (rule 12);
    - an exact removal beside a range, an exact removal or a most below
      1, a least below 0, a least above its most, and a removal that
      follows an input arc;
    - an entry whose number follows an input arc, or that passes on,
      where the reaching arc takes other than exactly one token.
15. Each of these is refused as it is made, and fails the firing's try,
    whatever the function makes of the refusal:
    - a change at a place the reach does not name or the net lacks;
    - a put of a token not of its place's type, or whose key cannot be
      read (`nets-and-tokens.md` 12);
    - a put of a token one of whose nets may not enter (rule 19), or
      two of whose nets share a name;
    - a put beyond an entry's most, or where it puts nothing;
    - a removal beyond an entry's most, or where it removes nothing;
    - a removal of a token the place does not hold, of a token a firing
      of that net holds, or of a token whose net has a firing reserved,
      in flight or between tries at any depth;
    - a removal of a token the function removed already.

    A write refused for several reasons tells them all, as one failure,
    in the order of `from-outside.md` 2. A firing that has ended, a net
    it only reads, a net inside the one it took and a replacement are of
    the first step, told alone. What the reach does not allow is of the
    third, after a place that is no port: a place it does not name, else
    a put and then a removal beyond its most. A token the function
    removed already is of the fourth. The firing keeps the first refused
    write.

    Where its real-time limit, its deadline or a cancel then ends the
    firing, that is its failure, and the refusal is told after it
    (`firing.md` 20).
16. A firing fails as it lands where, for an entry, its transition
    function put or removed fewer than its least or other than its exact
    count, put a new token where the entry passes on, or a passed-on
    token where it does not.
17. What a transition function writes into a carried net lands with its
    firing, all or nothing with its outputs: a failed firing leaves the
    net as it was.
18. A firing takes a token only where each net the token carries has,
    for each entry:
    - at a place with a capacity, room for the entry's most less the
      least it removes, never below 0, which the firing reserves as it
      takes the token, so that a function that removes first swaps the
      token at a full place;
    - at any entry's place, with a capacity or not, no fewer tokens than
      the least it removes, a token a firing of that net holds not
      counted.

    Any other token is passed over as one its filter refuses. Where the
    entry's number follows an arc of all, that arc takes no more than
    the room in the net of the token taken plus that least.
19. A net arriving in a place by any path, the initial marking included,
    is refused when an arc that takes from that place reaches one of the
    net's places that has a capacity with no most for what the
    transition function puts there, or that is a quantitative place,
    whatever the entry says: no transition function changes an amount in
    a net it took. What is to change one is put at another place there,
    as a token. At a subnet's port the arcs of both nets count.

Drawn: the place that holds the nets has a cell for each place a reach
of an arc at it names, in the order first named, as a subnet place has
one for each port; a port so reached holds them under its name. Each
entry is an arrow from the transition into its cell for what its
function puts and one out of the cell to the transition for what it
removes, each writing its number at the cell as an arc of the same
numbers would: nothing for exactly one, `0..any` for a put of any
number, and `passes on bus` on the arrow in where the entry passes on.
The arc that takes the token is drawn as any arc.

## Readers, holders and turns

20. A transition function that only reads a token only reads the nets
    that token carries. No transition function fires or steps a net its
    firing took or read, and a carried net does not run while a firing
    reads its token.

    While a firing, reserved, in flight or between tries, has taken or
    reads a token, or its abandoned function keeps it (`firing.md` 18),
    nothing except its transition function changes the nets the token
    carries, at any depth: a write, a setting, a fire, a launch, a
    cancel, a catch-up, a control's press and a load there are refused,
    and nothing there launches, lands or fails.
    - A function running there as the token was taken (`enabling.md` 8)
      runs on. What it returned is kept with the moment it returned,
      which is what its limits are judged by, and its thread stays
      counted (`firing.md` 15).
    - A run going on in a net so held, or held at a port (rule 5),
      launches nothing until it is let go, and waits for that where it
      has something to launch or a firing in flight. In a net held at a
      port a firing in flight does land.
    - A firing there past its deadline between tries or in flight, past
      its real-time limit, or whose cancel was asked (`firing.md` 23),
      fails at the first call that lands once the token is let go, one
      past a limit saying when the limit passed and which firing held
      its net.

    A firing that took such a token and fails puts it back, and the work
    inside lands there. One that lands has moved the net with its work:
    each firing in it lands, or goes on to its next try, in that net
    where the token now is, its launch told at the old place and its
    landing at the new, and the stepping rule of the new place orders
    the net from then on.

    As a firing whose arc cancels what is reserved lands, and before its
    landing is told, every firing reserved or between tries in the nets
    of the tokens that arc took, at any depth, is cancelled, whether
    those tokens are consumed or passed on; a firing that fails cancels
    nothing.
21. A token whose net has a firing in flight, at any depth, is in use to
    the arcs `enabling.md` 8 lists. A step, or a fire with no transition
    named, in the net around that finds a firable transition waiting for
    such a token holds the nets the tokens of its binding carry, and
    those of every token a filter over all of its arcs that take all
    would be handed: each launches nothing new, refusing a fire, a step,
    a run and the launch of a reservation, but no cancel or write.

    Only such a step or fire ends the hold, once it finds the transition
    offered to the selector, no longer firable, or waiting only for
    firings reserved; a fire by name in the net around neither begins
    nor ends one.
22. A fire with no transition named fires one transition anywhere in the
    tree except in the nets of passive places. A firing inside is
    launched and landed within the call, or left reserved if it waits
    for its launch, or between tries if a try failed. A step launches
    only the net's own transitions.

    A run fires in its net and every net inside it, except:
    - the nets of passive places;
    - the nets of tokens a firing took or reads;
    - a subnet while a firing has an arc on one of its ports (rule 5);
    - a net held still (rule 21).

    Where it does not fire, what it still does differs:
    - in the nets of passive places it lands and launches the tries due,
      as where it fires (`firing.md` 4, 27);
    - in a subnet held at a port, and in a net held still, it lands, and
      launches no try until the hold ends (`firing.md` 27);
    - in the nets of tokens a firing took or reads it neither lands nor
      launches until the token is let go (rule 20).

    It launches the tries due in the nets around it too (`firing.md` 2),
    and while a firing around it holds its net it wakes as that firing's
    next try is due. A firing around it that fails does not end the run.
23. Each place that holds nets, and each subnet place, has a stepping
    rule, which the program may change while the net lives, as it may
    set a parameter there (`from-outside.md` 6), and which a save keeps
    (`from-outside.md` 10):

    | Stepping rule | Who fires when |
    | --- | --- |
    | inner first, the default | The net around fires only once its nets have nothing to launch. |
    | take turns | The net around and each of its nets fire in turn. |
    | outer first | Its nets fire only when the net around and its take-turns nets have nothing to launch. |
    | passive | Only the program fires its nets. |

    A stepping rule orders launches: it makes no net wait for a function
    that is running. In a round of a concurrent run (`firing.md` 4) a
    net gives the turn to its inner-first nets, then to itself and its
    take-turns nets, one after another from the one after the last that
    launched, then to its outer-first nets, and a later of the three
    launches only where the earlier launched nothing in that round. A
    turn is a maximal step. A net whose work waits for a thread, or that
    is held (rules 5, 20, 21), has nothing to launch. Inner-first nets,
    and outer-first nets, take no turns among themselves.

    A fire with no transition named tries the inner-first nets, then the
    net itself and its take-turns nets in turn, and then the outer-first
    nets. The turns go on after the one that last fired in its turn, the
    net itself or a take-turns net, or begin with the net itself where
    none has fired yet or that one has left. Nets go in the order their
    places are declared, then of their tokens, oldest first, then in the
    order a token gives its nets, and a net inside whose turn comes does
    the same within itself. A net of a take-turns place whose turn fires
    has had its turn whatever comes of the firing, what no firing
    catches (`in-python.md` 22) included. A step the program asks for,
    and a fire that names its transition, take no turn.
