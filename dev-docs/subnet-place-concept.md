# A subnet place: the concept

Written 2026-11-21 and revised the same day after its open questions were
gone through one at a time; the first write-up's working name, "net place",
read as "a place in a net". Built in both runtimes from
`subnet-place-spec.md`, which says how, and DESIGN §6.7 describes the
result. This file keeps the concept and the reasons for each choice.

## The three terms

| Term | Meaning |
|---|---|
| place | an ordinary place that holds tokens |
| **subnet place** | a place that has a subnet inside it |
| **port place** | an ordinary place inside a subnet that the net around it can also reach |

```
world
└─ Level 3            (a subnet place)
   ├─ Lobby           (a port place of Level 3)
   ├─ Arena
   └─ Treasury        (a subnet place inside Level 3's subnet)
      ├─ Deposit      (a port place of Treasury)
      └─ Vault
```

"Port place" is the literature's word. The net inside a subnet place is
also an *inner net*, the word already used for a net carried by a token.

## Why this form

The consumers need a container for state that changes over time, between
the firings of the net around it. In a Petri net state lives in places, so
the nested thing is a place. A game's levels are the example: the outer net
says which level a character is in, each level is a subnet place, and
looking inside one shows what is happening there. From the outer net a
subnet place stands where a place stands, and each edge names the port it
delivers to or takes from. Its subnet is a separate net, built from a
template, isolated (tokens cross only through port places), and one per
subnet place, shared by every token that arrives and kept for as long as the
outer net lives.

## The rules agreed, and why

- **The subnet's definition owns its interface.** A port place is a place
  the definition marks as a port, so every subnet place built from one
  template has the same ports, and the outside cannot open a place the
  author did not expose.
- **One kind of port place.** A place is not an entry or an exit: direction
  comes from the edges that touch it, and a place may be read, added to and
  taken from by several transitions.
- **A port place belongs to both nets**, with one set of tokens. The outer
  net refers to one by a pair, the subnet place and the port, with no
  combined name. Its edges to a port are ordinary edges.
- **No token keeps its identity across the border**, since a token crosses
  only through a firing of an outer transition, and a firing consumes
  tokens and produces new ones. Each change is told once, by the net whose
  transition made it. Failure works at each level as it always did.
- **A port place is never a subnet place**, so no edge crosses two borders.
  Each level hands things inward with a transition of its own, which keeps
  the path visible in the drawing and the log.
- **One stepping rule per place that holds nets**: inner first (the
  default), take turns, outer first, or passive. Inner first gives nesting a
  meaning that fits in one line: whenever the outer net fires, the inside is
  at rest. The rule decides which transition fires next and nothing more. It
  replaced the default of outer first for nets carried by tokens, and the
  old setting for a whole net and the separate passive setting went with it,
  so that the rule per place is the only way to say it. An inside that never
  comes to rest stops the outer net under inner first, so such a place is
  set to take turns or passive, and a net driven by time is given time as
  tokens, a beat on every tick.
- **Nothing finer goes into the engine.** Control is handed over with tokens
  through port places: a `Go` token the inside needs, a `Done` token the
  outside waits for, or a budget of tokens each inner move takes one of.
  That is visible in the drawing and the log, where an engine setting is
  not. The principle: prefer what can be modelled in the net over a rule
  hidden in the engine.
- Firing in parallel across levels is left out of a first version: one
  firing at a time across the whole tree.
- **Addresses become lists of steps**, so that no character in a name has a
  special meaning, and the protocol becomes version 2. Both runtimes gain
  subnet places in the same round.
- **Viewers**: closed, a box with rounded corners holding a circle per port
  place, where the outer net's arrows end; opened, the subnet in the three
  ways a token's net is already shown. Unfolding the box inside the outer
  drawing is for a second round. The first round covered the desktop viewer
  in full and the closed symbol in the Python library's Graphviz drawing;
  the web app and the share page were left out, and moved to version 2 on
  2026-11-25.

## How it relates to what exists

| | Lives | Copies |
|---|---|---|
| A net carried by a token (DESIGN §6.6) | as long as the token | one per token, made at run time |
| A subnet place | as long as the outer net | one, fixed when the net is built |

The two go together: several fights at once, one per location, are tokens
that each carry a net, and a level everyone passes through is a subnet
place. A subnet place is built on the machinery nets carried by tokens
already had: lifted events, paths, deep stepping, templates, and the
viewers' ways of looking inside.

## What it does not cover

- **A place shared by sibling subnets.** A port place is shared by a subnet
  and the net around it, and by no one else. A large flat net whose
  subsystems all read a few hub places stays a flat net.
- **A net run as a pure function inside a transition.** A body can already
  build and run a net to completion, unseen; making that visible is a
  different feature and is not planned.

## Considered and set aside

| Form | Why not |
|---|---|
| A net inside a transition, one run per firing | Models a step that starts and ends, not state that lasts, and needs new firing rules. |
| A module pasted into the same net (the literature's substitution transition) | No isolation and no stepping of its own. |
| Folding name-prefix clusters in the drawing | Looks like nesting without being it. |
| Entry places and exit places as two kinds | Direction is a matter of edges, and a place may be read, added to and taken from by several transitions. |
| Turn counts, or a firing that hands control over, in the engine | The same is modelled with tokens through port places, in plain sight. |
| A port place that is itself a subnet place | Only saves a forwarding transition, and hides the path. |

In the literature's terms, tokens that carry nets are *nets within nets*
(object nets). A subnet place is nearest to the *substitution place* of
hierarchical coloured nets, with port places as there, and with the
difference that the inside here is a net of its own with its own stepping.
