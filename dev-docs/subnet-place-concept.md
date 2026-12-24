# Subnet places and groups: the reasons

Agreed with the owner on 2026-11-21, one question at a time, and built in both
libraries, the wire and the viewer. The rules are in
`rules/nets-inside-nets.md` and `rules/nets-and-tokens.md` 4; this file
keeps why each choice was made and what was set aside. What stage 6 is to
change is in `API_MODEL.md`, "Nets inside nets".

## The terms

| Term | Meaning |
|---|---|
| place | an ordinary place that holds tokens |
| **subnet place** | a place that has a subnet inside it |
| **port place** | an ordinary place inside a subnet that the net around it can also reach |
| **group** | a named set of places and transitions of one net, that only drawings read |

"Port place" is the literature's word. The net inside a subnet place is
also an *inner net*, the word used for a net carried by a token.

## Why a place

The nets that use this need a container for state that changes over time,
between the firings of the net around it. In a Petri net state lives in
places, so the nested thing is a place. A game's levels are the example:
the outer net says which level a character is in, each level is a subnet
place, and looking inside one shows what is happening there. Its subnet is
a separate net, built from a template, isolated (tokens cross only through
port places), one per subnet place, and kept for as long as the outer net
lives.

| | Lives | Copies |
|---|---|---|
| A net carried by a token | as long as the token | one per token, made at run time |
| A subnet place | as long as the outer net | one, fixed when the net is built |

The two go together: several fights at once, one per location, are tokens
that each carry a net, and a level everyone passes through is a subnet
place.

## The choices, and why

- **Prefer what can be modelled in the net over a rule hidden in the
  engine.** Control is handed over with tokens through port places: a `Go`
  token the inside needs, a `Done` token the outside waits for, or a budget
  of tokens each inner move takes one of. That is visible in the drawing
  and the log, where an engine setting is not.
- **The subnet's definition owns its interface.** A port place is a place
  the definition marks as a port, so every subnet place built from one
  template has the same ports, and the outside cannot open a place the
  author did not expose.
- **One kind of port place.** Direction comes from the arcs that touch it,
  and a place may be read, added to and taken from by several transitions
  (port directions are planned for hosting a subnet apart, stage 6).
- **A port place belongs to both nets**, with one set of tokens. The outer
  net names one by a pair, the subnet place and the port, with no combined
  name: no character in a name has a special meaning, so a reference to
  something inside another thing is a pair or a list of steps.
- **A port place is never a subnet place**, so no arc crosses two borders.
  Each level hands things inward with a transition of its own, which keeps
  the path visible in the drawing and the log.
- **One stepping rule per place that holds nets**, inner first by default.
  Inner first gives nesting a meaning that fits in one line: whenever the
  outer net fires, the inside has nothing to launch. An inside that always
  has stops the outer net under inner first, so such a place is set to
  take turns or passive. The rule per place replaced one policy for a whole
  tree, with nothing kept of the old one.
- **In Rust, a port is a window**: the outer net has a slot and a `PlaceId`
  for each port, whose tokens live in the subnet, so every id minted into a
  port place is the subnet's. A first design had an outer firing borrow
  the port's queue into the window for the length of the firing; a trial
  dropped it, since the two nets' counts then differ during a flight, ids
  collide, and two firings in flight on one port lose a token.

## Groups

A net whose rules all read and change one shared place cannot be split
into subnets without moving those rules to the outer net, which leaves the
first view no simpler (a game's trial, 2026-11-21). Such a net stays flat,
and is read by gathering its parts under names.

| | Group | Subnet place |
|---|---|---|
| What it is | a label on parts of one net | a separate net held by a place |
| Token logic | the flat net's, unchanged | its own net, its own ids and turns |
| Shared places | yes, freely | no, only ports |
| What it is for | reading a large flat net | a part that is really separate |

A group is part of the definition, so a duplicate or a template carries it
and a marking does not. Declaring a group never changes the order in which
places and transitions are declared, since that order has meaning for
stepping and ties. A shared place is best left in no group: hidden in a
closed group, its arcs out are drawn from the box. A group's open frame is
dotted so that it does not read as a subnet place or an exposed net's
place, which is dashed.

## Set aside

| Form | Why not |
|---|---|
| A net inside a transition, one run per firing | Models a step that starts and ends, not state that lasts; it is the invocation transition of `FUTURE.md`, a different feature |
| A module pasted into the same net (the literature's substitution transition) | No isolation and no stepping of its own |
| Folding name-prefix clusters in the drawing | Looks like nesting without being it; groups replaced it |
| Entry places and exit places as two kinds | Direction is a matter of arcs |
| Turn counts, or a firing that hands control over, in the engine | The same is modelled with tokens through port places, in plain sight |
| A port place that is itself a subnet place | Only saves a forwarding transition, and hides the path |

Not covered, and not planned: a place shared by sibling subnets (fusion
places, `FUTURE.md`); a step limit against a net that never rests; a
builder shorthand for a forwarding transition; a group inside a group, or
one that spans nets; a colour or a description for a group; the definition
saying which groups start closed. A large flat net whose subsystems all
read a few hub places stays a flat net.

In the literature's terms, tokens that carry nets are *nets within nets*
(object nets). A subnet place is nearest to the *substitution place* of
hierarchical coloured nets, with port places as there, and with the
difference that the inside here is a net of its own with its own stepping.
