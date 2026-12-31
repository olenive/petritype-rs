//! The cells of a place that holds nets, on the protocol's conformance nets:
//! the same cells, in the same order, as `petritype-dot` draws, and every
//! net without a reach laid out to the same numbers as before the cells.

use std::collections::HashMap;

use petritype::{ArcInfo, Lent, Net, NetBuilder, PlaceId, Reach, TakeArc};
use petritype_layout::{ArrowEnd, Bounds, Direction, GhostSide, Layout, LayoutNode, Point};
use petritype_runner::Params;

use crate::nets;

/// Each conformance net of the runner's example, by its name.
fn conformance() -> Vec<(&'static str, Net)> {
    let none = Params::new();
    let bakery = serde_json::from_value(serde_json::json!({})).expect("the defaults");
    let built = [
        ("parcel-distribution", nets::parcel_distribution(&none)),
        (
            "transit",
            nets::transit_net::build_city()
                .map(|city| city.net)
                .map_err(|e| petritype_runner::LoadError::Other(e.to_string())),
        ),
        ("wildlife", nets::wildlife(&none)),
        ("shop", nets::shop(&none)),
        ("traffic-light", nets::traffic_light(&none)),
        ("turns", nets::turns::turns(&none)),
        ("levels", nets::levels(&none)),
        ("exposed-levels", nets::exposed_levels(&none)),
        ("groups", nets::groups::groups(&none)),
        (
            "workshop",
            nets::workshop::workshop(&none, &nets::executor::Steps::default()),
        ),
        ("cellar", nets::cellar::cellar(&none)),
        ("harbour", nets::harbour::harbour(&none)),
        ("odd-names", nets::odd_names::odd_names(&none)),
        ("couriers", nets::couriers::couriers(&none)),
        ("roll-call", nets::roll_call::roll_call(&none)),
        ("trays", nets::trays::trays(&none)),
        ("post-office", nets::post_office::post_office(&none)),
        ("ballroom", nets::ballroom::ballroom(&none)),
        ("kitchen", nets::kitchen::kitchen(&none)),
        ("depot", nets::depot::depot(&none)),
        ("crew", nets::crew::crew(&none)),
        ("bakery", nets::bakery::bakery(bakery)),
        ("kiln", nets::kiln::kiln(&none)),
        ("scrapyard", nets::scrapyard::scrapyard(&none)),
    ];
    built
        .into_iter()
        .map(|(name, net)| (name, net.unwrap_or_else(|e| panic!("{name}: {e}"))))
        .collect()
}

/// Whether an arc of `net` names a reach.
fn reaches(net: &Net) -> bool {
    net.arcs()
        .any(|arc| matches!(arc, ArcInfo::Input { reaches, .. } if !reaches.is_empty()))
}

// ----- the cells petritype-dot draws --------------------------------------

/// A yard of buses, each a net: a subnet place `Yard` whose port `Lot`
/// holds them, and beside it `Depot`, which holds them too. `Wash` takes a
/// bus from `Lot`, reaching `Seats` and `Bays`, and one from `Depot`,
/// reaching `Engine`; `Tidy` moves a bus from `Lot` to `Depot`, reaching
/// `Bays` and `Wheels`; `Service` moves one back, reaching `Engine` and
/// `Seats`.
fn yard() -> Net {
    let mut inner = NetBuilder::new();
    let lot = inner.place_nested::<Net>("Lot");
    inner.port(lot);
    let mut b = NetBuilder::new();
    let yard = b.subnet_place("Yard", inner.build().expect("the yard builds"));
    let lot = b.port_of::<Net>(yard, "Lot");
    let depot = b.place_nested::<Net>("Depot");
    b.transition(
        "Wash",
        (
            TakeArc::new(lot)
                .reaching([Reach::new("Seats").removes(1), "Bays".into()])
                .named("bus"),
            TakeArc::new(depot).reaching(["Engine"]).named("spare"),
        ),
        (
            lot.named("bus").passing_on("bus"),
            depot.named("spare").passing_on("spare"),
        ),
        |bus: Lent<Net>, spare: Lent<Net>| (bus.pass_on(), spare.pass_on()),
    );
    b.transition(
        "Tidy",
        (TakeArc::new(lot).reaching(["Bays", "Wheels"]).named("bus"),),
        (depot.named("bus").passing_on("bus"),),
        |bus: Lent<Net>| (bus.pass_on(),),
    );
    b.transition(
        "Service",
        (TakeArc::new(depot)
            .reaching(["Engine", "Seats"])
            .named("bus"),),
        (lot.named("bus").passing_on("bus"),),
        |bus: Lent<Net>| (bus.pass_on(),),
    );
    b.build().expect("the net builds")
}

/// The cells `petritype-dot` draws for each place of `net` that has any,
/// by the place: the fields `<reachK>` of a place's record, and
/// `<portPreachK>` of a subnet place's for its `P`th port, `K` counting
/// from 0 in the order drawn.
fn dot_cells(net: &Net) -> HashMap<PlaceId, Vec<String>> {
    let text = petritype_dot::dot(net);
    let places: Vec<(PlaceId, Option<PlaceId>)> =
        net.places().map(|(id, info)| (id, info.port_of)).collect();
    let mut out: HashMap<PlaceId, Vec<String>> = HashMap::new();
    for (index, &(id, _)) in places.iter().enumerate() {
        let head = format!("p{index} [");
        let Some(line) = text
            .lines()
            .map(str::trim_start)
            .find(|line| line.starts_with(&head))
        else {
            continue;
        };
        let ports: Vec<PlaceId> = places
            .iter()
            .filter(|(_, of)| *of == Some(id))
            .map(|&(port, _)| port)
            .collect();
        for (tag, name) in record_fields(line) {
            let (holder, at) = match tag.strip_prefix("port").and_then(|t| t.split_once("reach")) {
                Some((port, at)) => (ports[port.parse::<usize>().expect("a number")], at),
                None => match tag.strip_prefix("reach") {
                    Some(at) => (id, at),
                    None => continue,
                },
            };
            let cells = out.entry(holder).or_default();
            assert_eq!(
                at.parse::<usize>().expect("a number"),
                cells.len(),
                "{line}"
            );
            cells.push(name);
        }
    }
    out
}

/// Each field of the record label in `line` that has a name, as
/// `(name, text)`: `<reach0> Orders In` is `("reach0", "Orders In")`, a
/// character escaped with a backslash read as itself.
fn record_fields(line: &str) -> Vec<(String, String)> {
    let mut fields = Vec::new();
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                chars.next();
            }
            '<' => {
                let tag: String = chars.by_ref().take_while(|&c| c != '>').collect();
                if chars.peek() == Some(&' ') {
                    chars.next();
                }
                let mut text = String::new();
                while let Some(&c) = chars.peek() {
                    match c {
                        '|' | '}' => break,
                        '\\' => {
                            chars.next();
                            text.extend(chars.next());
                        }
                        _ => {
                            text.push(c);
                            chars.next();
                        }
                    }
                }
                fields.push((tag, text));
            }
            _ => {}
        }
    }
    fields
}

/// The shape of a node that is not a box, where the layout put it: a
/// place's circle, a port's in its box, or a transition.
fn shape(layout: &Layout, node: LayoutNode) -> Option<Bounds> {
    let at = layout.position_of(node)?;
    let half = match node {
        LayoutNode::Place(place) => {
            let r = layout.radius_of_place(place)?;
            Point::new(r, r)
        }
        LayoutNode::Transition(_) => layout.transition_size / 2.0,
    };
    Some(Bounds::from_center_half_size(at, half))
}

/// Whether two boxes share more than an edge.
fn overlap(a: Bounds, b: Bounds) -> bool {
    a.min.x < b.max.x - 0.01
        && b.min.x < a.max.x - 0.01
        && a.min.y < b.max.y - 0.01
        && b.min.y < a.max.y - 0.01
}

#[test]
fn a_place_s_cells_are_the_cells_petritype_dot_draws() {
    let mut nets: Vec<(&str, Net)> = conformance()
        .into_iter()
        .filter(|(_, net)| reaches(net))
        .collect();
    let named: Vec<&str> = nets.iter().map(|(name, _)| *name).collect();
    assert_eq!(named, ["transit", "trays", "post-office", "kiln"]);
    nets.push(("a yard", yard()));
    for (name, net) in &nets {
        let drawn = dot_cells(net);
        assert!(!drawn.is_empty(), "{name}");
        for direction in [Direction::TopDown, Direction::LeftRight] {
            let mut layout = Layout::default().with_direction(direction);
            layout.compute(net);
            let mut cells = Vec::new();
            for (id, info) in net.places() {
                let laid: Vec<&str> = layout
                    .reach_cells(id)
                    .iter()
                    .map(|cell| cell.name.as_str())
                    .collect();
                let dot: Vec<&str> = drawn.get(&id).map_or(Vec::new(), |names| {
                    names.iter().map(String::as_str).collect()
                });
                assert_eq!(laid, dot, "{name}, {direction:?}: {}", info.name);
                cells.extend(layout.reach_cells(id).iter().map(|cell| {
                    Bounds::from_center_half_size(cell.centre, Point::new(cell.radius, cell.radius))
                }));
            }
            // No cell on another, on a node's own shape, or outside the
            // bounds.
            let bounds = layout.bounds().expect("laid out");
            let nodes: Vec<LayoutNode> = net
                .places()
                .map(|(id, _)| LayoutNode::Place(id))
                .chain(net.transitions().map(|(id, _)| LayoutNode::Transition(id)))
                .collect();
            for (i, &cell) in cells.iter().enumerate() {
                assert!(bounds.contains(cell.min) && bounds.contains(cell.max));
                for &other in &cells[i + 1..] {
                    assert!(!overlap(cell, other), "{name}: {cell:?} {other:?}");
                }
                for &node in &nodes {
                    if let Some(at) = shape(&layout, node) {
                        assert!(
                            !overlap(cell, at),
                            "{name}, {direction:?}: {node:?} on {cell:?}"
                        );
                    }
                }
            }
        }
    }

    // What they are.
    let cells_of = |net: &Net, place: &str| {
        let mut layout = Layout::default();
        layout.compute(net);
        // By the places' names, a port's included, which `place_named`
        // does not find.
        let (id, _) = net
            .places()
            .find(|(_, info)| info.name == place)
            .expect("a place");
        layout
            .reach_cells(id)
            .iter()
            .map(|cell| cell.name.clone())
            .collect::<Vec<_>>()
    };
    let net = |wanted: &str| &nets.iter().find(|(name, _)| *name == wanted).unwrap().1;
    assert_eq!(cells_of(net("trays"), "Field"), ["Orders In", "Shots Out"]);
    for station in ["Depot", "Central", "Harbour", "Airport"] {
        assert_eq!(
            cells_of(net("transit"), station),
            ["Door", "Departure Signal"]
        );
    }
    assert_eq!(cells_of(net("post-office"), "Posts"), ["Inbox", "Ledger"]);
    assert_eq!(cells_of(net("kiln"), "Crates"), ["Slots"]);
    assert_eq!(cells_of(net("a yard"), "Lot"), ["Seats", "Bays", "Wheels"]);
    assert_eq!(cells_of(net("a yard"), "Depot"), ["Engine", "Seats"]);
}

// ----- nets without a reach, to the number --------------------------------

/// A node as a number: a place by its index, a transition by 1000 more.
fn code(node: LayoutNode) -> f32 {
    match node {
        LayoutNode::Place(p) => p.index() as f32,
        LayoutNode::Transition(t) => 1000.0 + t.index() as f32,
    }
}

fn side(side: GhostSide) -> f32 {
    if side == GhostSide::Input { 0.0 } else { 1.0 }
}

fn b4(b: Bounds) -> [f32; 4] {
    [b.min.x, b.min.y, b.max.x, b.max.y]
}

/// Every number a layout of `net` answers with, in a fixed order; an answer
/// of `None` is `-1e9`.
fn numbers(layout: &Layout, net: &Net) -> Vec<f32> {
    const NONE: f32 = -1e9;
    let mut out = Vec::new();
    let groups: Vec<String> = layout.group_names().map(str::to_owned).collect();
    let group = |name: Option<&str>| {
        name.and_then(|n| groups.iter().position(|g| g == n))
            .map_or(NONE, |i| i as f32)
    };
    let nodes = net
        .places()
        .map(|(id, _)| LayoutNode::Place(id))
        .chain(net.transitions().map(|(id, _)| LayoutNode::Transition(id)));
    for node in nodes {
        match layout.placement(node) {
            Some(p) => out.extend([p.rank as f32, p.order as f32, p.position.x, p.position.y]),
            None => out.push(NONE),
        }
        match layout.position_of(node) {
            Some(at) => out.extend([at.x, at.y]),
            None => out.push(NONE),
        }
        let half = layout.half_extent(node);
        out.extend([
            half.x,
            half.y,
            group(layout.group_of(node)),
            group(layout.hidden_in(node)),
        ]);
        if let LayoutNode::Place(place) = node {
            out.push(layout.radius_of_place(place).unwrap_or(NONE));
            out.push(if layout.is_ghosted(place) { 1.0 } else { 0.0 });
            if let Some(at) = layout.position_of_token(place, 7) {
                out.extend([at.x, at.y]);
            }
            if let Some(drawn) = layout.subnet_box(place) {
                out.extend([
                    drawn.centre.x,
                    drawn.centre.y,
                    drawn.size.x,
                    drawn.size.y,
                    drawn.corner_radius,
                ]);
                out.extend(b4(drawn.title).into_iter().chain(b4(drawn.count)));
                for c in &drawn.ports {
                    out.extend([c.place.index() as f32, c.centre.x, c.centre.y, c.radius]);
                    out.extend(b4(c.count));
                }
            }
        }
    }
    for (p, t, s) in layout.ghosts().collect::<Vec<_>>() {
        let at = layout.ghost_position(p, t, s).expect("a ghost");
        out.extend([p.index() as f32, t.index() as f32, side(s), at.x, at.y]);
    }
    for (p, g, s) in layout.group_ghosts().collect::<Vec<_>>() {
        let at = layout.group_ghost_position(p, g, s).expect("a ghost");
        out.extend([p.index() as f32, group(Some(g)), side(s), at.x, at.y]);
    }
    for name in &groups {
        out.push(if layout.is_group_closed(name) {
            1.0
        } else {
            0.0
        });
        if let Some(frame) = layout.group_bounds(name) {
            out.extend(b4(frame));
        }
        if let Some(drawn) = layout.group_box(name) {
            out.extend([
                drawn.centre.x,
                drawn.centre.y,
                drawn.size.x,
                drawn.size.y,
                drawn.corner_radius,
            ]);
            out.extend(b4(drawn.title).into_iter().chain(b4(drawn.count)));
        }
    }
    let end = |end: &ArrowEnd| match end {
        ArrowEnd::Node(node) => code(*node),
        ArrowEnd::Group(name) => -1.0 - group(Some(name)),
    };
    for arrow in layout.merged_arrows() {
        out.extend([
            end(&arrow.from),
            end(&arrow.to),
            f32::from(u8::from(arrow.back)),
        ]);
        for &(from, to) in &arrow.arcs {
            out.extend([code(from), code(to)]);
        }
    }
    let mut back: Vec<[f32; 2]> = layout
        .back_arcs()
        .map(|(a, b)| [code(a), code(b)])
        .collect();
    back.sort_by(|a, b| a.partial_cmp(b).expect("no NaN"));
    out.extend(back.into_iter().flatten());
    if let Some(b) = layout.bounds() {
        out.extend(b4(b));
    }
    out.push(layout.rank_count() as f32);
    out
}

/// FNV-1a over the bits of each number, so that a change of a single bit of
/// any of them changes it.
fn digest(numbers: &[f32]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for n in numbers {
        for byte in n.to_bits().to_le_bytes() {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
    }
    hash
}

/// Each conformance net without a reach, laid out top down, left to right,
/// and with every group closed, by a name for the pair.
fn without_reaches() -> Vec<(String, Vec<f32>)> {
    let mut out = Vec::new();
    for (name, net) in conformance() {
        if reaches(&net) {
            continue;
        }
        let right = Layout::default().with_direction(Direction::LeftRight);
        let mut unfitted = Layout::default();
        unfitted.fit_labels = false;
        let mut layouts = vec![
            ("down", Layout::default()),
            ("right", right.clone()),
            ("down, labels not fitted", unfitted),
        ];
        if net.groups().next().is_some() {
            layouts.push(("down, closed", Layout::default().with_closed(net.groups())));
            layouts.push(("right, closed", right.with_closed(net.groups())));
        }
        for (how, mut layout) in layouts {
            layout.compute(&net);
            out.push((format!("{name}, {how}"), numbers(&layout, &net)));
        }
    }
    out
}

/// What [`without_reaches`] gave at 7d78590, the commit before reach
/// cells came to the layout: for each layout, how many numbers and their
/// [`digest`]. The workshop's three are its own since it gained `Sent` and
/// `Ship` (2026-12-18), the kitchen's since it gained `Line Up`
/// (2026-12-19), the depot's since it gained `pick`, `scan`,
/// `consolidate` and `send_back` (2026-12-22), and the levels' and the turns'
/// since the first gained their gates and the second took the place of an
/// older net (2026-12-31), each as its Python twin did:
/// nets without a reach still. The scrapyard's are those it came with
/// (2026-12-31).
const BEFORE: [(&str, usize, u64); 62] = [
    ("parcel-distribution, down", 105, 0xcf9f940e3fa818a4),
    ("parcel-distribution, right", 105, 0x771ba967458564d9),
    (
        "parcel-distribution, down, labels not fitted",
        105,
        0xcf9f940e3fa818a4,
    ),
    ("wildlife, down", 159, 0x2202dad6ea0ca463),
    ("wildlife, right", 159, 0x84b2058adb77c836),
    ("wildlife, down, labels not fitted", 159, 0xc051ccff8cdedfcf),
    ("shop, down", 71, 0x7cc933310f852d95),
    ("shop, right", 71, 0xd094b0b501c6af6d),
    ("shop, down, labels not fitted", 71, 0x6afb42d06c39e325),
    ("traffic-light, down", 93, 0x69ba43d0782c85fe),
    ("traffic-light, right", 93, 0x3e7ba2dfc1a528fa),
    (
        "traffic-light, down, labels not fitted",
        93,
        0x69ba43d0782c85fe,
    ),
    ("turns, down", 85, 0xc7205aa5a74e9a01),
    ("turns, right", 85, 0x65592a470e9995f2),
    ("turns, down, labels not fitted", 85, 0xc7205aa5a74e9a01),
    ("levels, down", 235, 0x7f44c9a91cac8285),
    ("levels, right", 235, 0xc025076422c1615a),
    ("levels, down, labels not fitted", 235, 0x7f44c9a91cac8285),
    ("exposed-levels, down", 235, 0x7f44c9a91cac8285),
    ("exposed-levels, right", 235, 0xc025076422c1615a),
    (
        "exposed-levels, down, labels not fitted",
        235,
        0x7f44c9a91cac8285,
    ),
    ("groups, down", 109, 0x99e151c3d9facfb1),
    ("groups, right", 109, 0x3118fcabf80fcd15),
    ("groups, down, labels not fitted", 109, 0x99e151c3d9facfb1),
    ("groups, down, closed", 93, 0x067a823389634db3),
    ("groups, right, closed", 93, 0x0bd0f6be7305c228),
    ("workshop, down", 219, 0x10731fd947e75c0b),
    ("workshop, right", 219, 0xa3d517a25156a5ce),
    ("workshop, down, labels not fitted", 219, 0x10731fd947e75c0b),
    ("cellar, down", 87, 0xf7913ccde9f256df),
    ("cellar, right", 87, 0x238a1b8eac046aad),
    ("cellar, down, labels not fitted", 87, 0xf7913ccde9f256df),
    ("harbour, down", 53, 0x78a65f90535fb79e),
    ("harbour, right", 53, 0xbdea0978e45d513a),
    ("harbour, down, labels not fitted", 53, 0x78a65f90535fb79e),
    ("odd-names, down", 75, 0x405e08b7d0371750),
    ("odd-names, right", 75, 0xb336fafe72d95f5f),
    ("odd-names, down, labels not fitted", 75, 0x405e08b7d0371750),
    ("couriers, down", 97, 0x8f701d8a3733f125),
    ("couriers, right", 97, 0xad061be9418dd4a4),
    ("couriers, down, labels not fitted", 97, 0x8f701d8a3733f125),
    ("roll-call, down", 153, 0x5d3f132ff1b44ca8),
    ("roll-call, right", 153, 0x42f6630661171391),
    (
        "roll-call, down, labels not fitted",
        153,
        0xdd695ba0b0d04444,
    ),
    ("ballroom, down", 67, 0x22f991cd7976d2e2),
    ("ballroom, right", 67, 0x2952b8cabb6742d0),
    ("ballroom, down, labels not fitted", 67, 0x22f991cd7976d2e2),
    ("kitchen, down", 375, 0x14d02f661558e9f2),
    ("kitchen, right", 375, 0xefa6050da690ea92),
    ("kitchen, down, labels not fitted", 375, 0x14d02f661558e9f2),
    ("depot, down", 339, 0x328438ffbd52f518),
    ("depot, right", 339, 0xa921746a565f7e83),
    ("depot, down, labels not fitted", 339, 0x4df7708b5f311c56),
    ("crew, down", 81, 0xf451c6f5ffa61370),
    ("crew, right", 81, 0x24d79e9f087c5c80),
    ("crew, down, labels not fitted", 81, 0xf451c6f5ffa61370),
    ("bakery, down", 247, 0xa1a9df197c3154b3),
    ("bakery, right", 247, 0xed1b7172b60fe51d),
    ("bakery, down, labels not fitted", 247, 0xa1a9df197c3154b3),
    ("scrapyard, down", 53, 0x27270870760778d3),
    ("scrapyard, right", 53, 0xaa09e7b9de4ac18b),
    ("scrapyard, down, labels not fitted", 53, 0x27270870760778d3),
];

#[test]
fn a_net_without_a_reach_lays_out_to_the_same_numbers_as_before_reach_cells() {
    let now = without_reaches();
    assert_eq!(now.len(), BEFORE.len());
    for ((name, numbers), (was_name, count, was)) in now.iter().zip(BEFORE) {
        assert_eq!(name, was_name);
        assert_eq!(
            (numbers.len(), digest(numbers)),
            (count, was),
            "{name}: {numbers:?}"
        );
    }
}

// ----- cells beside a place and their names -------------------------------

/// The distance from `p` to the segment from `a` to `b`.
fn distance_to_segment(p: Point, a: Point, b: Point) -> f32 {
    let d = b - a;
    let along = ((p.x - a.x) * d.x + (p.y - a.y) * d.y) / (d.x * d.x + d.y * d.y);
    p.distance(a + d * along.clamp(0.0, 1.0))
}

/// On `trays`, `Hand Over`, before `Field`, and `Change Order`, after it,
/// both put into `Orders In` of the unit it holds, and `Collect`, after
/// it, takes from `Shots Out`: `Orders In` goes beside the circle, to its
/// right top down and under it left to right, and `Shots Out` after it. No
/// arrow to either runs through the circle: the line it is drawn on, from
/// the transition's centre to the cell's, keeps out of it.
#[test]
fn trays_puts_the_cell_named_from_both_sides_beside_field() {
    let net = nets::trays::trays(&Params::new()).expect("trays builds");
    let field = net.place_named("Field").expect("a place");
    for direction in [Direction::TopDown, Direction::LeftRight] {
        let mut layout = Layout::default().with_direction(direction);
        layout.compute(&net);
        let centre = layout.position_of_place(field).unwrap();
        let r = layout.place_radius;
        let at = |name: &str| {
            let id = net.transition_named(name).expect("a transition");
            layout.position_of_transition(id).unwrap()
        };
        let orders = layout.reach_cell(field, "Orders In").expect("a cell");
        let shots = layout.reach_cell(field, "Shots Out").expect("a cell");
        match direction {
            Direction::TopDown => {
                assert!(at("Hand Over").y > centre.y);
                assert!(at("Change Order").y < centre.y && at("Collect").y < centre.y);
                assert_eq!(orders.centre.y, centre.y);
                assert!(orders.centre.x - orders.radius > centre.x + r);
                assert!(shots.centre.y + shots.radius < centre.y - r);
            }
            Direction::LeftRight => {
                assert!(at("Hand Over").x < centre.x);
                assert!(at("Change Order").x > centre.x && at("Collect").x > centre.x);
                assert_eq!(orders.centre.x, centre.x);
                assert!(orders.centre.y + orders.radius < centre.y - r);
                assert!(shots.centre.x - shots.radius > centre.x + r);
            }
        }
        for (from, cell) in [
            ("Hand Over", orders),
            ("Change Order", orders),
            ("Collect", shots),
        ] {
            let near = distance_to_segment(centre, at(from), cell.centre);
            assert!(near > r, "{direction:?}: {from} {near} from the circle");
        }
    }
}

/// On every conformance net with a reach, and the yard: each cell of an
/// ordinary place has room for its name, clear of every node's shape,
/// every cell and every other cell's name; a port's cells in its subnet
/// place's box have none.
#[test]
fn every_cell_name_is_clear_on_the_conformance_nets() {
    let mut nets: Vec<(&str, Net)> = conformance()
        .into_iter()
        .filter(|(_, net)| reaches(net))
        .collect();
    nets.push(("a yard", yard()));
    for (name, net) in &nets {
        for direction in [Direction::TopDown, Direction::LeftRight] {
            let mut layout = Layout::default().with_direction(direction);
            layout.compute(net);
            let mut shapes: Vec<Bounds> = net
                .places()
                .map(|(id, _)| LayoutNode::Place(id))
                .chain(net.transitions().map(|(id, _)| LayoutNode::Transition(id)))
                .filter_map(|node| shape(&layout, node))
                .collect();
            let mut labels: Vec<Bounds> = Vec::new();
            for (id, _) in net.places() {
                if let Some(drawn) = layout.subnet_box(id) {
                    shapes.push(drawn.bounds());
                    for port in &drawn.ports {
                        assert!(port.cells.iter().all(|cell| cell.label.is_none()), "{name}");
                    }
                    continue;
                }
                let in_box = net.places().any(|(subnet, _)| {
                    layout
                        .subnet_box(subnet)
                        .is_some_and(|drawn| drawn.ports.iter().any(|port| port.place == id))
                });
                for cell in layout.reach_cells(id) {
                    shapes.push(Bounds::from_center_half_size(
                        cell.centre,
                        Point::new(cell.radius, cell.radius),
                    ));
                    if !in_box {
                        labels.push(cell.label.expect("room for the name"));
                    }
                }
            }
            for (i, &label) in labels.iter().enumerate() {
                for &other in &shapes {
                    assert!(
                        !overlap(label, other),
                        "{name}, {direction:?}: {label:?} {other:?}"
                    );
                }
                for &other in &labels[i + 1..] {
                    assert!(
                        !overlap(label, other),
                        "{name}, {direction:?}: {label:?} {other:?}"
                    );
                }
            }
            assert!(!labels.is_empty(), "{name}");
        }
    }
}
