# Spec: groups, a drawing-only label on parts of a net

Written 2026-11-21 and built the next day in both runtimes, the wire, the
layout crate and the viewer, in place of the viewer's clusters by name
prefix. DESIGN §6.8 and the code carry the rules and the API
(`NetBuilder::group`, `in_group`, `TransitionBuilder::group`; Python
`group=`); this file keeps the decisions, their reasons, the order the work
went in, and where the build settled what the text left open (§12).

## 0. What a group is, and what it is not

A **group** is a named set of places and transitions of one net, stated in
the net's definition, that only drawings read. The engine never does:
firing, stepping, ids, saving and the events are those of the same net with
no groups.

A group is not a subnet place, and the two are kept apart in name, in the
definition and in the picture.

| | Group | Subnet place |
|---|---|---|
| What it is | a label on parts of one net | a separate net held by a place |
| Token logic | the flat net's, unchanged | its own net, its own ids and turns |
| Shared places | yes, freely | no, only ports |
| What it is for | reading a large flat net | a part that is really separate |

Three rules carry over from the subnet places work: no character in a name
has a special meaning; one way to say each thing, with what it replaces
removed in the same change; the two runtimes behave the same.

Why it is wanted: a net whose rules all read and change one shared place
cannot be split into subnets without moving those rules to the outer net,
which leaves the first view no simpler (Unfamiliar's trial of 21 November,
`unfamiliar/dev-docs/PETRITYPE_GROUPS_REQUEST.md`).
Such a net stays flat, and is read by gathering its parts under names.

## 1. The rules

A group belongs to one net (a subnet, or a net a token carries, has its
own); a node is in one group or in none; groups do not nest; a group has a
unique name and nothing else; groups keep the order they are declared in,
which drawings follow; groups are part of the definition, so a fork or a
template carries them and a marking does not; and a node's own name is
unchanged by its group.

## 2. What an author writes

A handle in Rust, a name in Python (`group=` on the three node classes),
set on the node. Declaring a group never changes the order in which places
and transitions are declared, since that order has meaning for stepping and
for ties.

## 3. The wire

Optional fields, so protocol version 2 stays (a reader ignores what it does
not know, PROTOCOL.md §10): `topology.groups?`, the group names in declared
order, and `group?` on a place, a subnet place and a transition. Every
net's own topology carries its own groups. Nothing else names a group. The
shared fixture is `11_groups.json`.

## 4. The layout crate

- Clustering by name prefix goes, and names are shown whole.
- **An open group** is laid out as a cluster was: on its own, packed in
  declared order, with a frame and room for its title. An edge that crosses
  a frame takes no part in the layout.
- **Nodes in no group** are laid out together as one block with no frame,
  where they had shared an untitled frame.
- **A closed group** is one node, a box with its name and the count of
  tokens inside, that joins the block of nodes in no group and takes part
  in its ranking: an edge between a member and a node outside counts as an
  edge of the box, an edge wholly inside is not drawn, and several edges
  between the box and one node become one arrow each way. With every group
  closed the layout is one layered drawing of boxes and the nodes in no
  group.
- A net with no groups lays out exactly as a net with no clustering did, to
  the same numbers.

## 5. The viewer

- **Every view draws groups**, the canvas, the side panel and the inner
  windows, local and remote, because the groups come with the net. No
  setting turns them on.
- **Open**: a frame titled with the group's name, with a broken outline so
  that it does not read as a subnet place: dashed as specified and built,
  dotted since 2026-11-28, when an open net's places took the dashes (§6).
- **Closed**: a box with the same outline, the group's name and the count of
  tokens in its places, with no port circles. Arrows end at its edge, it
  flashes when one of its transitions fires, and tokens are not drawn
  inside it.
- **Closing and opening** happen in place, and the view is laid out again.
  The state is the viewer's alone, per view: not in the definition, not on
  the wire, not saved.
- **At the start every group is closed**, so that a large net first shows
  as a few named boxes and the nodes in no group; the configuration can ask
  for all open.
- The view filter names groups where it named clusters. The thumbnail packs
  groups and takes no notice of closed.

## 6. Graphviz, in both runtimes

A group is a Graphviz cluster, a dotted frame with the group's name (dashed
until 2026-11-28, when an open net's places took the dashes). Closing is
for the viewer and is not drawn here.

## 7. What was removed, and who had to change

The viewer's and the layout crate's clustering by name prefix, with its
separator and the shortening of names inside a frame. Within the three
repositories only tests used it. Cyberpunk was the one program that relied
on it (eleven prefixes over about 130 names, a `--clusters` flag and keys
of its own): it builds against pinned copies, and on moving its pins
declares eleven groups, drops the prefixes from its names, and makes its
flag and keys name groups. Unfamiliar declares its four groups and needs
nothing else.

## 9. Order of work

One branch, `groups`, in each of the three repositories, one commit per
step, each passing its repository's gates on its own.

| Step | What | Where |
|---|---|---|
| 1 | The protocol text | Python repo |
| 2 | Declaring and reading groups, the Graphviz frames | Rust core, Python library |
| 3 | The topology fields, the conformance net, `11_groups.json` | both runners |
| 4 | Groups in place of clustering, and closed groups | `petritype-layout` |
| 5 | Frames in every view, closing and opening, the filter | viewer |

## 10. Out of scope

A group inside a group. A group that spans nets. A colour or a description
for a group. The definition saying which groups start closed. A place shared
by sibling subnets. Unfolding a subnet place inside the outer drawing.

## 12. As built

- **Order of groups.** In Rust it is the order the groups are declared in.
  In Python a group exists from its first use, reading the places and then
  the transitions. A Rust group can be declared and left empty; it is listed
  and draws nothing.
- **Misuse in Rust.** Two groups of one name, a node in two groups and a
  port's outer handle in a group are build errors (a port is drawn in its
  subnet place's box and goes where the box goes). A group handle from
  another builder panics, as a foreign place handle does. None of these can
  arise in Python.
- **Ports on the wire.** A port listed in a subnet place's `ports` carries
  no `group`; its group shows in the subnet's own topology.
- **The layout.** Nodes in no group are packed first, before the framed
  groups. A ghosted place joined to a closed group gets one ghost on each
  side of the box that it uses. A ghosted place hidden in a closed group has
  no ghosts, so its edges to the outside are drawn straight from the box: a
  shared place is best left in no group.
- **The viewer.** `O` opens or closes the selected group, `[` closes every
  group of the view and `]` opens every one; `GroupsAtStart` (closed by
  default) is the configuration, and the `remote` example takes
  `--open-groups`. A closed box counts every token in the group's places,
  and for a subnet place the tokens its ports hold. A reset, a reload, and
  going into or out of an inner net start a view closed again.
- **The history player** moves a past token into and out of a closed box as
  the live drawing does, and a firing wholly inside one box moves nothing
  and changes the count. While the history is shown, a box on the canvas
  takes the mark of the transitions it hides: lit when one fires, the
  running colour while one is in flight, the failed colour after a failure.
- **A firing inside a subnet place** hidden in a closed group flashes the
  group's box, as a firing of one of the group's own transitions does.
