//! The cells of a place that holds nets, drawn as an ordinary place: which
//! side of its circle each goes on, where it and its name go, and the room
//! they take. The cells of a port drawn in its subnet place's box are the
//! box's (`boxes.rs`).

use crate::boxes::{BoxSide, PORT_SPACING, split_sides};
use crate::{Bounds, COUNT_WIDTH, Direction, Layout, Point, ReachCell};

/// The room between a place's circle, or its labels where they reach
/// further toward them, and its cells or their names.
const CELL_GAP: f32 = 6.0;
/// How wide a character of a cell's name is drawn, as an estimate: the
/// renderer's 10-point text, the size of a ghost's name, in a font whose
/// characters are six tenths of their size wide.
const CELL_CHAR_WIDTH: f32 = 6.0;
/// The height of a cell's name.
const CELL_NAME: f32 = 14.0;
/// The room between a cell's circle and its name.
const CELL_NAME_GAP: f32 = 4.0;

/// Where a cell of a place that holds nets goes, by the transitions whose
/// arcs name it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CellSide {
    /// Before the place's circle along the main axis: every such
    /// transition is in an earlier rank.
    Before,
    /// After it: every such transition is in a later rank.
    After,
    /// Beside it, across the main axis: some are in earlier ranks and some
    /// in later ones, so that a cell before or after the circle would have
    /// an arrow across it.
    Beside,
}

impl CellSide {
    /// The side of a cell named by arcs to `before` transitions in earlier
    /// ranks and `after` in later ones, or `None` when it is named by none
    /// in the same block.
    pub(crate) fn of(before: usize, after: usize) -> Option<Self> {
        match (before > 0, after > 0) {
            (true, true) => Some(Self::Beside),
            (true, false) => Some(Self::Before),
            (false, true) => Some(Self::After),
            (false, false) => None,
        }
    }
}

/// How wide a cell's name called `name` is drawn, as an estimate.
fn name_width(name: &str) -> f32 {
    name.chars().count() as f32 * CELL_CHAR_WIDTH
}

/// The box around a cell's circle.
fn shape(cell: &ReachCell) -> Bounds {
    Bounds::from_center_half_size(cell.centre, Point::new(cell.radius, cell.radius))
}

/// How long a run of slots this wide is, with the room between neighbours.
fn run(slots: &[f32]) -> f32 {
    slots.iter().sum::<f32>() + slots.len().saturating_sub(1) as f32 * PORT_SPACING
}

impl Layout {
    /// The plan of the cells of a place named `name`, each name given with
    /// its side, in the order first named. A cell with no side joins the
    /// side before or after the circle with more cells, the side the ranks
    /// come from on a tie, as a port does.
    ///
    /// Each cell's name goes on a side of it no arrow of its reach comes
    /// from. Top down, the cells before and after the circle are a row
    /// above or below it, centred on it, each name between its cell and the
    /// circle, and the cells beside it a row to the right of the circle,
    /// whose left holds the place's name and count, each name to the right
    /// of its cell. Left to right, the cells before and after are a column
    /// left or right of the circle, centred on it, each name between its
    /// cell and the circle, and the cells beside it a row under the count,
    /// centred on the circle, each name under its cell; the row is far
    /// enough under the count that an arrow from a transition in the next
    /// rank, level with the place, passes under the count too. Everything
    /// is clear of the circle, the place's name and count, and each other.
    pub(crate) fn plan_cells(&self, name: &str, sides: &[(String, Option<CellSide>)]) -> CellPlan {
        let along: Vec<(&str, Option<BoxSide>)> = sides
            .iter()
            .filter_map(|(cell, side)| {
                let side = match side {
                    Some(CellSide::Beside) => return None,
                    Some(CellSide::Before) => Some(BoxSide::Before),
                    Some(CellSide::After) => Some(BoxSide::After),
                    None => None,
                };
                Some((cell.as_str(), side))
            })
            .collect();
        let (before, after) = split_sides(&along);
        let beside: Vec<&str> = sides
            .iter()
            .filter(|(_, side)| *side == Some(CellSide::Beside))
            .map(|(cell, _)| cell.as_str())
            .collect();
        // The circle and the place's name and count.
        let label = self.place_reach(name, Point::ZERO);
        let mut cells = match self.direction {
            Direction::TopDown => {
                let mut cells = self.row(&before, label.max.y + CELL_GAP, 1.0, true);
                cells.extend(self.row(&after, -label.min.y + CELL_GAP, -1.0, true));
                cells.extend(self.beside_row(&beside, label.max.x + CELL_GAP));
                cells
            }
            Direction::LeftRight => {
                let mut cells = self.column(&before, -label.min.x + CELL_GAP, -1.0);
                cells.extend(self.column(&after, label.max.x + CELL_GAP, 1.0));
                // Under the count, far enough that a straight arrow to a
                // cell from a transition in the next rank, level with the
                // place, passes under the count too.
                let under = -label.min.y + CELL_GAP;
                let (level, count) = (self.rank_sep, COUNT_WIDTH / 2.0);
                let mut edge = under;
                if level > count {
                    edge = edge.max(under * level / (level - count) - self.port_radius);
                }
                // And under any cell or name of the columns the row would
                // otherwise run into.
                let half = self.row_half(&beside);
                for room in cells
                    .iter()
                    .flat_map(|cell| std::iter::once(shape(cell)).chain(cell.label))
                    .filter(|room| room.min.x < half && room.max.x > -half)
                {
                    edge = edge.max(-room.min.y + CELL_GAP);
                }
                cells.extend(self.row(&beside, edge, -1.0, false));
                cells
            }
        };
        cells.sort_by_key(|cell| sides.iter().position(|(name, _)| *name == cell.name));
        let circle = Bounds::from_center_half_size(
            Point::ZERO,
            Point::new(self.place_radius, self.place_radius),
        );
        let room = cells.iter().fold(circle, |room, cell| {
            let room = room.union(shape(cell));
            cell.label.map_or(room, |label| room.union(label))
        });
        let r = self.place_radius;
        let (toward_before, toward_after) = match self.direction {
            Direction::TopDown => (room.max.y, -room.min.y),
            Direction::LeftRight => (-room.min.x, room.max.x),
        };
        CellPlan {
            cells,
            room,
            before: toward_before > r,
            after: toward_after > r,
        }
    }

    /// Half the length of a row of cells named `names`.
    fn row_half(&self, names: &[&str]) -> f32 {
        let slots: Vec<f32> = names
            .iter()
            .map(|name| (2.0 * self.port_radius).max(name_width(name)))
            .collect();
        run(&slots) / 2.0
    }

    /// A row of cells named `names`, left to right, centred across the
    /// place's centre and each as wide as its cell or its name: the row and
    /// the names together start `edge` from the centre, upward where
    /// `toward` is 1 and downward where it is -1, each name between its
    /// cell and the centre where `names_first`, beyond its cell otherwise.
    fn row(&self, names: &[&str], edge: f32, toward: f32, names_first: bool) -> Vec<ReachCell> {
        let r = self.port_radius;
        let (cell_at, name_at) = if names_first {
            (edge + CELL_NAME + CELL_NAME_GAP + r, edge + CELL_NAME / 2.0)
        } else {
            (edge + r, edge + 2.0 * r + CELL_NAME_GAP + CELL_NAME / 2.0)
        };
        let mut x = -self.row_half(names);
        names
            .iter()
            .map(|name| {
                let width = name_width(name);
                let slot = (2.0 * r).max(width);
                let across = x + slot / 2.0;
                x += slot + PORT_SPACING;
                ReachCell {
                    name: (*name).to_owned(),
                    centre: Point::new(across, toward * cell_at),
                    radius: r,
                    label: Some(Bounds::from_center_half_size(
                        Point::new(across, toward * name_at),
                        Point::new(width / 2.0, CELL_NAME / 2.0),
                    )),
                }
            })
            .collect()
    }

    /// A column of cells named `names`, top to bottom, centred down the
    /// place's centre: the column and the names together start `edge` from
    /// the centre, to the left where `toward` is -1 and to the right where
    /// it is 1, each name between its cell and the centre.
    fn column(&self, names: &[&str], edge: f32, toward: f32) -> Vec<ReachCell> {
        let r = self.port_radius;
        let widest = names
            .iter()
            .map(|name| name_width(name))
            .fold(0.0, f32::max);
        let x = toward * (edge + widest + CELL_NAME_GAP + r);
        let step = (2.0 * r).max(CELL_NAME) + PORT_SPACING;
        let top = names.len().saturating_sub(1) as f32 * step / 2.0;
        names
            .iter()
            .enumerate()
            .map(|(k, name)| {
                let width = name_width(name);
                let y = top - k as f32 * step;
                ReachCell {
                    name: (*name).to_owned(),
                    centre: Point::new(x, y),
                    radius: r,
                    label: Some(Bounds::from_center_half_size(
                        Point::new(x - toward * (r + CELL_NAME_GAP + width / 2.0), y),
                        Point::new(width / 2.0, CELL_NAME / 2.0),
                    )),
                }
            })
            .collect()
    }

    /// A row of cells named `names` to the right of the place's centre, on
    /// its line, starting `edge` from it, each name to the right of its
    /// cell and the next cell beyond the name.
    fn beside_row(&self, names: &[&str], edge: f32) -> Vec<ReachCell> {
        let r = self.port_radius;
        let mut x = edge;
        names
            .iter()
            .map(|name| {
                let width = name_width(name);
                let centre = Point::new(x + r, 0.0);
                let name_from = x + 2.0 * r + CELL_NAME_GAP;
                x = name_from + width + PORT_SPACING;
                ReachCell {
                    name: (*name).to_owned(),
                    centre,
                    radius: r,
                    label: Some(Bounds::from_corners(
                        Point::new(name_from, -CELL_NAME / 2.0),
                        Point::new(name_from + width, CELL_NAME / 2.0),
                    )),
                }
            })
            .collect()
    }

    /// The cells of `plan` for a place centred at `centre`.
    pub(crate) fn place_cells(&self, centre: Point, plan: &CellPlan) -> Vec<ReachCell> {
        plan.cells
            .iter()
            .map(|cell| ReachCell {
                name: cell.name.clone(),
                centre: centre + cell.centre,
                radius: cell.radius,
                label: cell
                    .label
                    .map(|label| Bounds::from_corners(label.min + centre, label.max + centre)),
            })
            .collect()
    }
}

/// The cells of a place that holds nets before it is placed.
#[derive(Debug, Clone)]
pub(crate) struct CellPlan {
    /// Each cell and its name's room about the place's centre, in the
    /// order first named.
    pub(crate) cells: Vec<ReachCell>,
    /// The box around the place's circle, its cells and their names, about
    /// the place's centre; the place's own name and count are not in it.
    pub(crate) room: Bounds,
    /// Whether the cells or their names reach further than the circle
    /// toward the side the ranks come from.
    pub(crate) before: bool,
    /// Whether they reach further than the circle toward the other side.
    pub(crate) after: bool,
}

#[cfg(test)]
mod tests {
    use petritype::{Lent, Net, NetBuilder, PlaceId, Reach, TakeArc};

    use super::{CELL_CHAR_WIDTH, CELL_NAME, CellSide};
    use crate::tests::{id_of, laid_out};
    use crate::{
        Bounds, COUNT_WIDTH, Direction, Layout, LayoutNode, PLACE_CHAR_WIDTH, Point, ReachCell,
    };

    /// `Start -> Fill -> Rank -> Drain -> Out`, where `Rank` holds nets
    /// and is named `name`: `Fill` takes from `Start` and from `Rank`,
    /// reaching `above`, and puts the net back, so that it ranks before
    /// `Rank`; `Drain` takes from `Rank`, reaching `below`, and ranks after
    /// it. A transition with nothing to reach is left out.
    fn rank(name: &str, above: &[&str], below: &[&str]) -> (Net, PlaceId) {
        let mut b = NetBuilder::new();
        let start = b.place::<u32>("Start");
        let rank = b.place_nested::<Net>(name);
        let out = b.place::<u32>("Out");
        if !above.is_empty() {
            b.transition(
                "Fill",
                (
                    TakeArc::new(start).named("start"),
                    TakeArc::new(rank)
                        .reaching(above.iter().map(|n| Reach::new(*n).at_most(1)))
                        .named("taxi"),
                ),
                (rank.named("taxi").passing_on("taxi"),),
                |_: Lent<u32>, taxi: Lent<Net>| (taxi.pass_on(),),
            );
        }
        if !below.is_empty() {
            b.transition(
                "Drain",
                (TakeArc::new(rank)
                    .reaching(below.iter().map(|n| Reach::new(*n).removes(1)))
                    .named("taxi"),),
                (out.named("out"),),
                |_: Lent<Net>| (1_u32,),
            );
        }
        (b.build().expect("the rank builds"), rank.id())
    }

    fn names(cells: &[ReachCell]) -> Vec<&str> {
        cells.iter().map(|c| c.name.as_str()).collect()
    }

    fn shape(cell: &ReachCell) -> Bounds {
        Bounds::from_center_half_size(cell.centre, Point::new(cell.radius, cell.radius))
    }

    /// Whether two boxes share more than an edge.
    fn overlap(a: Bounds, b: Bounds) -> bool {
        a.min.x < b.max.x - 0.01
            && b.min.x < a.max.x - 0.01
            && a.min.y < b.max.y - 0.01
            && b.min.y < a.max.y - 0.01
    }

    fn holds(outer: Bounds, inner: Bounds) -> bool {
        outer.contains(inner.min) && outer.contains(inner.max)
    }

    /// `Inspect` reaches `Log` and `Driver`, and `Shift`, declared after
    /// it, reaches `Driver`, `Seat` and `Log`: arc by arc and then entry by
    /// entry, the cells are `Log`, `Driver`, `Seat`. In the other order of
    /// the transitions, or of the arcs given, they are `Driver`, `Seat`,
    /// `Log`.
    #[test]
    fn cells_come_in_the_order_first_named() {
        let build = |inspect_first: bool| {
            let mut b = NetBuilder::new();
            let rank = b.place_nested::<Net>("Rank");
            let entries: [(&str, &[&str]); 2] = [
                ("Inspect", &["Log", "Driver"]),
                ("Shift", &["Driver", "Seat", "Log"]),
            ];
            let mut order = entries.to_vec();
            if !inspect_first {
                order.reverse();
            }
            for (name, reached) in order {
                b.transition(
                    name,
                    (TakeArc::new(rank)
                        .reaching(reached.iter().copied())
                        .named("taxi"),),
                    (rank.named("taxi").passing_on("taxi"),),
                    |taxi: Lent<Net>| (taxi.pass_on(),),
                );
            }
            (b.build().expect("the rank builds"), rank.id())
        };
        let (net, rank) = build(true);
        for direction in [Direction::TopDown, Direction::LeftRight] {
            let layout = laid_out(&net, Layout::default().with_direction(direction));
            assert_eq!(names(layout.reach_cells(rank)), ["Log", "Driver", "Seat"]);
        }
        let (other, other_rank) = build(false);
        let layout = laid_out(&other, Layout::default());
        assert_eq!(
            names(layout.reach_cells(other_rank)),
            ["Driver", "Seat", "Log"]
        );

        // The arcs as given, not as declared.
        let mut reversed = Layout::default();
        let mut arcs: Vec<_> = net.arcs().collect();
        arcs.reverse();
        reversed.compute_named(
            net.places().map(|(id, i)| (id, i.name.to_owned())),
            net.transitions().map(|(id, i)| (id, i.name.to_owned())),
            arcs,
            &[],
        );
        assert_eq!(names(reversed.reach_cells(rank)), ["Driver", "Seat", "Log"]);
    }

    #[test]
    fn a_place_s_cells_face_the_transitions_whose_arcs_name_them() {
        let (net, rank) = rank("Rank", &["Seat"], &["Log"]);
        let down = laid_out(&net, Layout::default());
        let centre = down.position_of_place(rank).unwrap();
        let fill = down
            .position_of_transition(net.transition_named("Fill").unwrap())
            .unwrap();
        let drain = down
            .position_of_transition(net.transition_named("Drain").unwrap())
            .unwrap();
        assert!(
            fill.y > centre.y && drain.y < centre.y,
            "Fill above, Drain below"
        );
        let seat = down.reach_cell(rank, "Seat").expect("a cell").centre;
        let log = down.reach_cell(rank, "Log").expect("a cell").centre;
        assert!(seat.y > centre.y && log.y < centre.y);
        assert_eq!((seat.x, log.x), (centre.x, centre.x), "centred across");

        let right = laid_out(&net, Layout::default().with_direction(Direction::LeftRight));
        let centre = right.position_of_place(rank).unwrap();
        let seat = right.reach_cell(rank, "Seat").unwrap().centre;
        let log = right.reach_cell(rank, "Log").unwrap().centre;
        assert!(seat.x < centre.x && log.x > centre.x);
        assert_eq!((seat.y, log.y), (centre.y, centre.y), "centred down");

        // Named only from below, every cell is below, in the order first
        // named, left to right.
        let (net, rank) = rank_only_below();
        let layout = laid_out(&net, Layout::default());
        let centre = layout.position_of_place(rank).unwrap();
        let cells = layout.reach_cells(rank);
        assert_eq!(names(cells), ["A", "B", "C"]);
        assert!(cells.iter().all(|c| c.centre.y < centre.y));
        assert!(cells[0].centre.x < cells[1].centre.x && cells[1].centre.x < cells[2].centre.x);
    }

    fn rank_only_below() -> (Net, PlaceId) {
        rank("Rank", &[], &["A", "B", "C"])
    }

    /// Every cell of `place` is clear of every other, of the place's
    /// circle, its name and its count, and of every other node; a
    /// transition is as far from the cells as from a place's circle; and the
    /// bounds and the place's half extent hold them.
    fn assert_clear(layout: &Layout, net: &Net, place: PlaceId, name: &str) {
        let centre = layout.position_of_place(place).unwrap();
        let own = layout.place_reach(name, centre);
        let cells = layout.reach_cells(place);
        let bounds = layout.bounds().unwrap();
        let extent =
            Bounds::from_center_half_size(centre, layout.half_extent(LayoutNode::Place(place)));
        for (i, a) in cells.iter().enumerate() {
            assert_eq!(a.radius, layout.port_radius);
            assert!(!overlap(shape(a), own), "{a:?} on the place or its labels");
            assert!(holds(bounds, shape(a)), "{a:?} outside the bounds");
            assert!(holds(extent, shape(a)), "{a:?} outside the half extent");
            for b in &cells[i + 1..] {
                assert!(
                    a.centre.distance(b.centre) >= a.radius + b.radius,
                    "{a:?} {b:?}"
                );
            }
        }
        let clearance = layout.box_clearance();
        let nodes = net
            .places()
            .map(|(id, _)| LayoutNode::Place(id))
            .chain(net.transitions().map(|(id, _)| LayoutNode::Transition(id)));
        for node in nodes {
            if node == LayoutNode::Place(place) {
                continue;
            }
            let at = layout.position_of(node).unwrap();
            let other = Bounds::from_center_half_size(at, layout.half_extent(node));
            for cell in cells {
                assert!(!overlap(other, shape(cell)), "{node:?} on {cell:?}");
                if let LayoutNode::Transition(_) = node {
                    // Along the main axis, from the cell's edge to the
                    // transition's.
                    let gap = match layout.direction {
                        Direction::TopDown => (at.y - cell.centre.y).abs() - cell.radius,
                        Direction::LeftRight => (at.x - cell.centre.x).abs() - cell.radius,
                    } - layout.main_half(layout.transition_size);
                    assert!(gap >= clearance - 0.01, "{node:?} {gap} from {cell:?}");
                }
            }
        }
    }

    #[test]
    fn nothing_overlaps_in_or_around_a_place_with_cells() {
        let many: Vec<String> = (0..9).map(|k| format!("Cell {k}")).collect();
        let many: Vec<&str> = many.iter().map(String::as_str).collect();
        let shapes: [(&[&str], &[&str]); 6] = [
            (&[], &["One"]),
            (&["One"], &[]),
            (&["Up"], &["Down"]),
            (&[], &many),
            (&many, &["A", "B", "C"]),
            (&many[..3], &many[3..]),
        ];
        for (above, below) in shapes {
            for name in ["Rank", "A rank of taxis with a long name"] {
                let (net, place) = rank(name, above, below);
                for direction in [Direction::TopDown, Direction::LeftRight] {
                    for fit_labels in [true, false] {
                        let mut layout = Layout::default().with_direction(direction);
                        layout.fit_labels = fit_labels;
                        layout.compute(&net);
                        let cells = layout.reach_cells(place);
                        assert_eq!(cells.len(), above.len() + below.len());
                        assert_clear(&layout, &net, place, name);
                    }
                }
            }
        }
        // Two places of nets side by side in one rank, each with a long row
        // or column of cells: neither's cells reach the other's.
        let mut b = NetBuilder::new();
        let mut places = Vec::new();
        for side in ["West", "East"] {
            let rank = b.place_nested::<Net>(side);
            let out = b.place::<u32>(format!("Out {side}"));
            b.transition(
                format!("Drain {side}"),
                (TakeArc::new(rank)
                    .reaching(many.iter().copied())
                    .named("taxi"),),
                (out.named("out"),),
                |_: Lent<Net>| (1_u32,),
            );
            places.push((rank.id(), side));
        }
        let net = b.build().expect("the net builds");
        for direction in [Direction::TopDown, Direction::LeftRight] {
            for fit_labels in [true, false] {
                let mut layout = Layout::default().with_direction(direction);
                layout.fit_labels = fit_labels;
                layout.compute(&net);
                let rank = |place| layout.placement(LayoutNode::Place(place)).unwrap().rank;
                assert_eq!(rank(places[0].0), rank(places[1].0), "one rank");
                for &(place, name) in &places {
                    assert_eq!(layout.reach_cells(place).len(), many.len());
                    assert_clear(&layout, &net, place, name);
                }
            }
        }
    }

    #[test]
    fn a_place_with_cells_keeps_its_circle_and_its_tokens() {
        let (net, rank) = rank("Rank", &["Seat"], &["Log", "Driver"]);
        let layout = laid_out(&net, Layout::default());
        let node = LayoutNode::Place(rank);
        let centre = layout.placement(node).unwrap().position;
        // The arc that takes the net ends on the place's own circle.
        assert_eq!(layout.position_of_place(rank), Some(centre));
        assert_eq!(layout.radius_of_place(rank), Some(layout.place_radius));
        assert_eq!(layout.position_of_token(rank, 0), Some(centre));
        // The half extent is the circle's and more, centred on it.
        let half = layout.half_extent(node);
        assert!(half.y > layout.place_radius);
        assert_eq!(half.x, layout.place_radius, "one cell a side is narrow");
        // The queries.
        let driver = layout.reach_cell(rank, "Driver").expect("a cell");
        assert_eq!(driver, &layout.reach_cells(rank)[2]);
        assert!(layout.reach_cell(rank, "Wheel").is_none());
        let start = id_of(&net, "Start");
        assert!(layout.reach_cells(start).is_empty());
        assert!(layout.reach_cell(start, "Seat").is_none());
        assert_eq!(
            layout.half_extent(LayoutNode::Place(start)),
            Point::new(layout.place_radius, layout.place_radius)
        );
    }

    #[test]
    fn an_open_group_frames_a_place_s_cells_and_a_closed_one_hides_them() {
        let mut b = NetBuilder::new();
        let taxis = b.group("Taxis");
        let rank = b.place_nested::<Net>("Rank");
        b.in_group(taxis, rank);
        let out = b.place::<u32>("Out");
        b.transition(
            "Drain",
            (TakeArc::new(rank)
                .reaching(["Log", "Driver", "Seat", "Boot", "Lamp"])
                .named("taxi"),),
            (out.named("out"),),
            |_: Lent<Net>| (1_u32,),
        );
        let net = b.build().expect("the net builds");
        let open = laid_out(&net, Layout::default());
        let cells = open.reach_cells(rank.id());
        assert_eq!(names(cells), ["Log", "Driver", "Seat", "Boot", "Lamp"]);
        // An open group's frame holds them.
        let frame = open.group_bounds("Taxis").expect("a frame");
        assert!(cells.iter().all(|cell| holds(frame, shape(cell))));
        let closed = laid_out(&net, Layout::default().with_closed(["Taxis"]));
        assert_eq!(
            closed.hidden_in(LayoutNode::Place(rank.id())),
            Some("Taxis")
        );
        assert!(closed.reach_cells(rank.id()).is_empty());
        assert!(closed.reach_cell(rank.id(), "Log").is_none());
    }

    /// A net shaped like the conformance net `trays`: `Start -> Fill ->
    /// Field`, where `Field` holds nets and is named `name`, and `Fill`
    /// takes from `Start` and from `Field`, reaching `fill`, and puts the
    /// net back, so that it ranks before `Field`; and after `Field`, for
    /// each of `after`, a transition `Take 0`, `Take 1` and so on that
    /// takes a net from `Field`, reaching the names given with it.
    fn trays_like(name: &str, fill: &[&str], after: &[&[&str]]) -> (Net, PlaceId) {
        let mut b = NetBuilder::new();
        let start = b.place::<u32>("Start");
        let field = b.place_nested::<Net>(name);
        b.transition(
            "Fill",
            (
                TakeArc::new(start).named("start"),
                TakeArc::new(field)
                    .reaching(fill.iter().copied())
                    .named("unit"),
            ),
            (field.named("unit").passing_on("unit"),),
            |_: Lent<u32>, unit: Lent<Net>| (unit.pass_on(),),
        );
        for (k, reached) in after.iter().enumerate() {
            let out = b.place::<u32>(format!("Out {k}"));
            b.transition(
                format!("Take {k}"),
                (TakeArc::new(field)
                    .reaching(reached.iter().copied())
                    .named("unit"),),
                (out.named("out"),),
                |_: Lent<Net>| (1_u32,),
            );
        }
        (b.build().expect("the net builds"), field.id())
    }

    /// The distance from `p` to the segment from `a` to `b`.
    fn distance_to_segment(p: Point, a: Point, b: Point) -> f32 {
        let d = b - a;
        let along = ((p.x - a.x) * d.x + (p.y - a.y) * d.y) / (d.x * d.x + d.y * d.y);
        p.distance(a + d * along.clamp(0.0, 1.0))
    }

    /// Whether the segment from `a` to `b` passes through the inside of
    /// `rect`.
    fn crosses(a: Point, b: Point, rect: Bounds) -> bool {
        let d = b - a;
        let (mut enter, mut leave) = (0.0_f32, 1.0_f32);
        for (p, q) in [
            (-d.x, a.x - rect.min.x),
            (d.x, rect.max.x - a.x),
            (-d.y, a.y - rect.min.y),
            (d.y, rect.max.y - a.y),
        ] {
            if p == 0.0 {
                if q <= 0.0 {
                    return false;
                }
            } else if p < 0.0 {
                enter = enter.max(q / p);
            } else {
                leave = leave.min(q / p);
            }
        }
        enter < leave
    }

    /// Where the name and the count of a place named `name` at `at` are
    /// drawn, without its circle: top down, to the left of the circle, as
    /// high as the circle; left to right, the name above the circle and
    /// the count, as wide as a count, under it.
    fn place_labels(layout: &Layout, name: &str, at: Point) -> Vec<Bounds> {
        let all = layout.place_reach(name, at);
        let r = layout.place_radius;
        match layout.direction {
            Direction::TopDown => vec![Bounds::from_corners(
                all.min,
                Point::new(at.x - r, all.max.y),
            )],
            Direction::LeftRight => {
                let name = name.chars().count() as f32 * PLACE_CHAR_WIDTH / 2.0;
                let count = COUNT_WIDTH / 2.0;
                vec![
                    Bounds::from_corners(
                        Point::new(at.x - name, at.y + r),
                        Point::new(at.x + name, all.max.y),
                    ),
                    Bounds::from_corners(
                        Point::new(at.x - count, all.min.y),
                        Point::new(at.x + count, at.y - r),
                    ),
                ]
            }
        }
    }

    /// The room of each cell of `place` and of its name.
    fn rooms(layout: &Layout, place: PlaceId) -> Vec<Bounds> {
        layout
            .reach_cells(place)
            .iter()
            .flat_map(|cell| [shape(cell), cell.label.expect("room for the name")])
            .collect()
    }

    /// Every cell of `place` has room for its name, as wide as the name
    /// and clear of every cell, of every other cell's name, of the place's
    /// circle, name and count, and of every other node's shape and
    /// cells.
    fn assert_names_clear(layout: &Layout, net: &Net, place: PlaceId, name: &str) {
        let centre = layout.position_of_place(place).unwrap();
        let own = layout.place_reach(name, centre);
        let cells = layout.reach_cells(place);
        for (i, a) in cells.iter().enumerate() {
            let label = a.label.expect("room for the name");
            let wide = a.name.chars().count() as f32 * CELL_CHAR_WIDTH;
            assert!(
                label.size().x >= wide - 0.01,
                "{a:?} narrower than its name"
            );
            assert!(
                label.size().y >= CELL_NAME - 0.01,
                "{a:?} lower than its name"
            );
            assert!(!overlap(label, own), "{a:?} on the place or its labels");
            for (j, b) in cells.iter().enumerate() {
                assert!(!overlap(label, shape(b)), "{a:?}'s name on {b:?}");
                if j > i {
                    assert!(!overlap(label, b.label.unwrap()), "{a:?} {b:?}");
                }
            }
        }
        let names: Vec<Bounds> = cells.iter().map(|cell| cell.label.unwrap()).collect();
        let nodes = net
            .places()
            .map(|(id, _)| LayoutNode::Place(id))
            .chain(net.transitions().map(|(id, _)| LayoutNode::Transition(id)));
        for node in nodes {
            if node == LayoutNode::Place(place) {
                continue;
            }
            let at = layout.position_of(node).unwrap();
            let mut others = vec![Bounds::from_center_half_size(
                at,
                layout.own_half_extent(node),
            )];
            if let LayoutNode::Place(other) = node {
                others.extend(rooms(layout, other));
            }
            for other in others {
                for &label in &names {
                    assert!(!overlap(other, label), "{node:?} on {label:?}");
                }
            }
        }
    }

    /// `Field`'s cell `X` is named by `Fill`, before it, and by a
    /// transition after it, and its cell `Y` only by one after it, as in
    /// `trays`: `X` goes beside the circle and `Y` after it. No arrow to
    /// `X` crosses the circle: the line it is drawn on, from the
    /// transition's centre to the cell's, keeps out of it, whichever of
    /// two transitions after the place names `X`. Nor does an arrow from a
    /// transition level with the place cross its name or its count. A cell
    /// named more often from one side than the other goes beside it too.
    #[test]
    fn a_cell_named_from_both_sides_goes_beside_the_circle() {
        let shapes: [&[&[&str]]; 3] = [&[&["Y"], &["X"]], &[&["X"], &["Y"]], &[&["X", "Y"]]];
        for after in shapes {
            let (net, place) = trays_like("Field", &["X"], after);
            let to_x = format!("Take {}", after.iter().position(|n| n[0] == "X").unwrap());
            // The ranks as far apart as by default, and nearer.
            let knobs = [Direction::TopDown, Direction::LeftRight].map(|direction| {
                [150.0, 110.0].map(|rank_sep| Layout {
                    rank_sep,
                    ..Layout::default().with_direction(direction)
                })
            });
            for knobs in knobs.into_iter().flatten() {
                let direction = knobs.direction;
                let layout = laid_out(&net, knobs);
                let centre = layout.position_of_place(place).unwrap();
                let r = layout.place_radius;
                let at = |name: &str| {
                    let id = net.transition_named(name).unwrap();
                    layout.position_of_transition(id).unwrap()
                };
                let x = layout.reach_cell(place, "X").expect("a cell");
                let y = layout.reach_cell(place, "Y").expect("a cell");
                let own = layout.place_reach("Field", centre);
                match direction {
                    Direction::TopDown => {
                        assert!(at("Fill").y > centre.y, "Fill above");
                        assert!(at(&to_x).y < centre.y && at("Take 0").y < centre.y);
                        // To the right of the circle, on its line: the
                        // place's name and count are to its left.
                        assert_eq!(x.centre.y, centre.y);
                        assert!(x.centre.x - x.radius > own.max.x);
                        assert!(y.centre.y + y.radius < own.min.y, "Y under it");
                    }
                    Direction::LeftRight => {
                        assert!(at("Fill").x < centre.x, "Fill to the left");
                        assert!(at(&to_x).x > centre.x && at("Take 0").x > centre.x);
                        // Under the count, centred on the circle.
                        assert_eq!(x.centre.x, centre.x);
                        assert!(x.centre.y + x.radius < own.min.y);
                        assert!(y.centre.x - y.radius > own.max.x, "Y to the right");
                    }
                }
                for from in ["Fill", to_x.as_str()] {
                    let from = at(from);
                    let near = distance_to_segment(centre, from, x.centre);
                    assert!(near > r, "{direction:?}: {near} from the circle");
                    let level = match direction {
                        Direction::TopDown => from.x == centre.x,
                        Direction::LeftRight => from.y == centre.y,
                    };
                    // Alone in their ranks, both are level with it.
                    assert!(level || after.len() > 1, "{direction:?}");
                    if level {
                        for label in place_labels(&layout, "Field", centre) {
                            assert!(!crosses(from, x.centre, label), "{direction:?}: {label:?}");
                        }
                    }
                }
                assert_clear(&layout, &net, place, "Field");
                assert_names_clear(&layout, &net, place, "Field");
            }
        }

        let (net, place) = trays_like("Field", &["X"], &[&["X"], &["X", "Y"]]);
        for direction in [Direction::TopDown, Direction::LeftRight] {
            let layout = laid_out(&net, Layout::default().with_direction(direction));
            let centre = layout.position_of_place(place).unwrap();
            let x = layout.reach_cell(place, "X").expect("a cell").centre;
            match direction {
                Direction::TopDown => assert_eq!(x.y, centre.y),
                Direction::LeftRight => assert_eq!(x.x, centre.x),
            }
        }
    }

    /// A cell's name goes on a side of it no arrow of its reach comes
    /// from: for a cell before or after the circle, between the cell and
    /// the circle; for a cell beside it, to the right of the cell top down
    /// and under it left to right.
    #[test]
    fn a_cell_s_name_is_on_a_side_no_arrow_comes_from() {
        let (net, place) = trays_like("Field", &["Up", "X"], &[&["Y"], &["X"]]);
        for direction in [Direction::TopDown, Direction::LeftRight] {
            let layout = laid_out(&net, Layout::default().with_direction(direction));
            let centre = layout.position_of_place(place).unwrap();
            let r = layout.place_radius;
            let cell = |name: &str| layout.reach_cell(place, name).expect("a cell");
            let (up, x, y) = (cell("Up"), cell("X"), cell("Y"));
            let label = |c: &ReachCell| c.label.expect("room for the name");
            match direction {
                Direction::TopDown => {
                    assert!(label(up).max.y <= up.centre.y - up.radius);
                    assert!(label(up).min.y >= centre.y + r);
                    assert!(label(y).min.y >= y.centre.y + y.radius);
                    assert!(label(y).max.y <= centre.y - r);
                    assert!(label(x).min.x >= x.centre.x + x.radius);
                    assert_eq!(label(x).center().y, x.centre.y);
                }
                Direction::LeftRight => {
                    assert!(label(up).min.x >= up.centre.x + up.radius);
                    assert!(label(up).max.x <= centre.x - r);
                    assert!(label(y).max.x <= y.centre.x - y.radius);
                    assert!(label(y).min.x >= centre.x + r);
                    assert!(label(x).max.y <= x.centre.y - x.radius);
                    assert_eq!(label(x).center().x, x.centre.x);
                }
            }
        }
    }

    /// Short names and long, on every side, and many cells: each name has
    /// room clear of everything near it, and the cells of a row are spaced
    /// by their names where those are wider than the cells.
    #[test]
    fn every_cell_has_room_for_its_name() {
        let long = [
            "A cell with a rather long name",
            "B",
            "Another cell with a long name",
        ];
        let many: Vec<String> = (0..9).map(|k| format!("Cell number {k}")).collect();
        let many: Vec<&str> = many.iter().map(String::as_str).collect();
        let mixed_above = ["Up", "Both", "A cell with a rather long name"];
        let mixed_below = [
            "Both",
            "Down with a long name",
            "A cell with a rather long name",
        ];
        // The last but one: a long column before the circle and a row of
        // two beside it, which left to right goes under the column.
        let shapes: [(&[&str], &[&str]); 8] = [
            (&["Up"], &["Down"]),
            (&long, &[]),
            (&[], &long),
            (&long, &long),
            (&mixed_above, &mixed_below),
            (&many, &many[3..]),
            (&many, &many[..2]),
            (&many, &many),
        ];
        for (above, below) in shapes {
            for name in ["Rank", "A rank of taxis with a long name"] {
                let (net, place) = rank(name, above, below);
                for direction in [Direction::TopDown, Direction::LeftRight] {
                    for fit_labels in [true, false] {
                        let mut layout = Layout::default().with_direction(direction);
                        layout.fit_labels = fit_labels;
                        layout.compute(&net);
                        assert_clear(&layout, &net, place, name);
                        assert_names_clear(&layout, &net, place, name);
                    }
                }
            }
        }

        // Named only from below, a row spaced by its long names.
        let (net, place) = rank("Rank", &[], &long);
        let layout = laid_out(&net, Layout::default());
        let cells = layout.reach_cells(place);
        for pair in cells.windows(2) {
            let wide = (pair[0].name.len() + pair[1].name.len()) as f32 * CELL_CHAR_WIDTH / 2.0;
            assert!(wide > 2.0 * pair[0].radius);
            assert!(pair[1].centre.x - pair[0].centre.x >= wide, "{pair:?}");
        }
    }

    /// Two places of nets side by side in one rank, each with cells named
    /// from both sides and from one, with long names: neither's cells or
    /// names reach the other's, nor, where the layout fits labels, its
    /// name and count.
    #[test]
    fn neighbouring_places_cells_and_names_keep_apart() {
        let names = [
            "A cell with a rather long name",
            "Short",
            "Another long cell name",
        ];
        let mut b = NetBuilder::new();
        let mut places = Vec::new();
        for side in ["West", "East"] {
            let start = b.place::<u32>(format!("Start {side}"));
            let rank = b.place_nested::<Net>(side);
            let out = b.place::<u32>(format!("Out {side}"));
            b.transition(
                format!("Fill {side}"),
                (
                    TakeArc::new(start).named("start"),
                    TakeArc::new(rank).reaching(names).named("taxi"),
                ),
                (rank.named("taxi").passing_on("taxi"),),
                |_: Lent<u32>, taxi: Lent<Net>| (taxi.pass_on(),),
            );
            b.transition(
                format!("Drain {side}"),
                (TakeArc::new(rank)
                    .reaching(names[..2].iter().copied().chain(["Gone"]))
                    .named("taxi"),),
                (out.named("out"),),
                |_: Lent<Net>| (1_u32,),
            );
            places.push((rank.id(), side));
        }
        let net = b.build().expect("the net builds");
        for direction in [Direction::TopDown, Direction::LeftRight] {
            for fit_labels in [true, false] {
                let mut layout = Layout::default().with_direction(direction);
                layout.fit_labels = fit_labels;
                layout.compute(&net);
                let rank = |place| layout.placement(LayoutNode::Place(place)).unwrap().rank;
                assert_eq!(rank(places[0].0), rank(places[1].0), "one rank");
                for &(place, name) in &places {
                    assert_eq!(layout.reach_cells(place).len(), 4);
                    assert_clear(&layout, &net, place, name);
                    assert_names_clear(&layout, &net, place, name);
                }
                if !fit_labels {
                    continue;
                }
                let (west, east) = (places[0], places[1]);
                for (a, b) in [(west, east), (east, west)] {
                    let other = layout.position_of_place(b.0).unwrap();
                    let labels = layout.place_reach(b.1, other);
                    for room in rooms(&layout, a.0) {
                        assert!(!overlap(room, labels), "{direction:?}: {room:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_place_s_room_holds_its_cells_and_their_names() {
        let sides = [
            ("Up".to_owned(), Some(CellSide::Before)),
            ("Both of them".to_owned(), Some(CellSide::Beside)),
            ("Down with a long name".to_owned(), Some(CellSide::After)),
            ("Nowhere".to_owned(), None),
            ("Both again".to_owned(), Some(CellSide::Beside)),
        ];
        for direction in [Direction::TopDown, Direction::LeftRight] {
            let layout = Layout::default().with_direction(direction);
            let plan = layout.plan_cells("Rank", &sides);
            let names: Vec<&str> = plan.cells.iter().map(|c| c.name.as_str()).collect();
            let given: Vec<&str> = sides.iter().map(|(name, _)| name.as_str()).collect();
            assert_eq!(names, given, "in the order first named");
            for cell in &plan.cells {
                assert!(holds(plan.room, shape(cell)), "{cell:?}");
                assert!(holds(plan.room, cell.label.unwrap()), "{cell:?}");
            }
            assert!(plan.before && plan.after);
            // A cell with no side joins the side with more: a tie, so the
            // side the ranks come from.
            let nowhere = plan.cells[3].centre;
            match direction {
                Direction::TopDown => assert!(nowhere.y > 0.0),
                Direction::LeftRight => assert!(nowhere.x < 0.0),
            }
            // Cells beside the circle alone reach further along the main
            // axis than it only left to right, where their row is longer
            // than the circle is wide: otherwise the ranks keep their gap.
            let beside =
                |names: [&str; 2]| names.map(|name| (name.to_owned(), Some(CellSide::Beside)));
            let short = layout.plan_cells("Rank", &beside(["A", "B"]));
            assert!(!short.before && !short.after, "{direction:?}");
            let long = layout.plan_cells("Rank", &beside(["Both of them", "Both again"]));
            let further = direction == Direction::LeftRight;
            assert_eq!((long.before, long.after), (further, further));
        }
    }

    #[test]
    fn a_cell_s_side_is_beside_where_transitions_on_both_sides_name_it() {
        assert_eq!(CellSide::of(1, 1), Some(CellSide::Beside));
        assert_eq!(CellSide::of(2, 1), Some(CellSide::Beside));
        assert_eq!(CellSide::of(1, 3), Some(CellSide::Beside));
        assert_eq!(CellSide::of(2, 0), Some(CellSide::Before));
        assert_eq!(CellSide::of(0, 1), Some(CellSide::After));
        assert_eq!(CellSide::of(0, 0), None);
    }

    /// An open group's frame holds the names of a place's cells, which
    /// are in the room the place takes.
    #[test]
    fn an_open_group_frames_a_place_s_cells_names() {
        let mut b = NetBuilder::new();
        let taxis = b.group("Taxis");
        let start = b.place::<u32>("Start");
        let rank = b.place_nested::<Net>("Rank");
        let out = b.place::<u32>("Out");
        b.in_group(taxis, start);
        b.in_group(taxis, rank);
        b.in_group(taxis, out);
        let reached = ["A cell with a rather long name", "Lamp", "Seat"];
        b.transition(
            "Fill",
            (
                TakeArc::new(start).named("start"),
                TakeArc::new(rank).reaching(reached).named("taxi"),
            ),
            (rank.named("taxi").passing_on("taxi"),),
            |_: Lent<u32>, taxi: Lent<Net>| (taxi.pass_on(),),
        );
        b.transition(
            "Drain",
            (TakeArc::new(rank)
                .reaching(["A cell with a rather long name", "Lamp", "Boot"])
                .named("taxi"),),
            (out.named("out"),),
            |_: Lent<Net>| (1_u32,),
        );
        let net = b.build().expect("the net builds");
        for direction in [Direction::TopDown, Direction::LeftRight] {
            let layout = laid_out(&net, Layout::default().with_direction(direction));
            let frame = layout.group_bounds("Taxis").expect("a frame");
            let cells = layout.reach_cells(rank.id());
            assert_eq!(cells.len(), 4);
            for cell in cells {
                assert!(holds(frame, cell.label.unwrap()), "{cell:?}");
            }
        }
    }
}
