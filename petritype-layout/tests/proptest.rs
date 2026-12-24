//! Property tests for `petritype-layout`: random net topologies (DAGs, cycles,
//! self-loops, multi-edges, disconnected components, groups, closed groups,
//! ghosting, subnet places with ports, carried-net reaches), knob sanitization,
//! determinism, and `serde` round-trips.

use std::collections::{BTreeSet, HashMap, HashSet};

use petritype::{
    ArcInfo, GroupRef, InhibitorArc, Lent, Net, NetBuilder, PassOn, PlaceId, PlaceRef, Reach,
    ReadArc, ResetArc, SurveyArc, TakeArc, TransitionId,
};
use petritype_layout::{
    ArrowEnd, Bounds, Direction, Ghosting, Layout, LayoutNode, LayoutPlace, LayoutTransition, Point,
};
use proptest::prelude::*;
use proptest::test_runner::{Config, FileFailurePersistence};

/// Build a `ProptestConfig` honoring `PROPTEST_CASES` with file failure
/// persistence disabled so failures never dirty the working tree.
fn config(default_cases: u32) -> Config {
    let cases = std::env::var("PROPTEST_CASES")
        .ok()
        .and_then(|value| value.parse::<u32>().ok())
        .filter(|&count| count > 0)
        .unwrap_or(default_cases);

    Config {
        cases,
        failure_persistence: Some(Box::new(FileFailurePersistence::Off)),
        ..Config::default()
    }
}

// ----- random net topology specification -------------------------------------

#[derive(Debug, Clone, Copy)]
enum SingleInputKind {
    Take,
    TakeTwo,
    Read,
    Inhibit,
    Reset,
    Survey,
}

#[derive(Debug, Clone, Copy)]
enum PairInputKind {
    TakeTake,
    TakeRead,
    TakeInhibit,
    TakeReset,
    ReadSurvey,
}

#[derive(Debug, Clone)]
enum TransitionSpec {
    Isolated {
        group: Option<usize>,
    },
    Source {
        out: usize,
        group: Option<usize>,
    },
    Single {
        kind: SingleInputKind,
        input: usize,
        out: Option<usize>,
        group: Option<usize>,
    },
    Pair {
        kind: PairInputKind,
        a: usize,
        b: usize,
        out1: Option<usize>,
        out2: Option<usize>,
        group: Option<usize>,
    },
    ReachCarried {
        carried_in: usize,
        carried_out: usize,
        cell_a: usize,
        cell_b: Option<usize>,
        group: Option<usize>,
    },
}

#[derive(Debug, Clone, Copy)]
enum GhostMode {
    None,
    FirstPlace,
    MinDegree(usize),
}

#[derive(Debug, Clone)]
struct TopologySpec {
    num_ordinary: usize,
    num_carried: usize,
    /// Number of ports for each subnet place.
    subnets: Vec<usize>,
    num_groups: usize,
    ordinary_groups: Vec<Option<usize>>,
    carried_groups: Vec<Option<usize>>,
    subnet_groups: Vec<Option<usize>>,
    transitions: Vec<TransitionSpec>,
    closed_mask: u8,
    ghost_mode: GhostMode,
    fit_labels: bool,
    long_names: bool,
}

const REACH_CELL_NAMES: [&str; 4] = ["Alpha", "Beta", "Gamma", "Delta"];

fn group_name(index: usize, long_names: bool) -> String {
    if long_names {
        format!("Subsystem Group Number {index}")
    } else {
        format!("G{index}")
    }
}

fn subnet_with_ports(port_count: usize, long_names: bool) -> Net {
    let mut b = NetBuilder::new();
    for p in 0..port_count {
        let name = if long_names {
            format!("Port Window {p}")
        } else {
            format!("Port{p}")
        };
        let place = b.place::<u32>(name);
        b.port(place);
    }
    let _internal = b.place::<u32>("Inner");
    b.build().expect("subnet builds")
}

impl TopologySpec {
    fn build(&self) -> (Net, Vec<String>, Option<String>) {
        let mut b = NetBuilder::new();
        let mut group_refs: Vec<GroupRef> = Vec::with_capacity(self.num_groups);
        let mut group_names: Vec<String> = Vec::with_capacity(self.num_groups);
        for g in 0..self.num_groups {
            let name = group_name(g, self.long_names);
            group_refs.push(b.group(&name));
            group_names.push(name);
        }

        // All u32-typed places usable as transition endpoints (ordinary places
        // plus port windows of subnet places).
        let mut u32_places: Vec<PlaceRef<u32>> = Vec::new();
        let mut first_ordinary_name: Option<String> = None;

        for i in 0..self.num_ordinary {
            let name = if self.long_names {
                format!("Ordinary Place Number {i}")
            } else {
                format!("P{i}")
            };
            if i == 0 {
                first_ordinary_name = Some(name.clone());
            }
            let p = b.place::<u32>(&name);
            if let Some(g) = self.ordinary_groups.get(i).copied().flatten()
                && g < group_refs.len()
            {
                b.in_group(group_refs[g], p);
            }
            u32_places.push(p);
        }

        let mut carried_places: Vec<PlaceRef<Net>> = Vec::new();
        for i in 0..self.num_carried {
            let name = if self.long_names {
                format!("Carried Fleet Place {i}")
            } else {
                format!("C{i}")
            };
            let p = b.place_nested::<Net>(&name);
            if let Some(g) = self.carried_groups.get(i).copied().flatten()
                && g < group_refs.len()
            {
                b.in_group(group_refs[g], p);
            }
            carried_places.push(p);
        }

        for (s_idx, &port_count) in self.subnets.iter().enumerate() {
            let name = if self.long_names {
                format!("Subnet Chamber {s_idx}")
            } else {
                format!("S{s_idx}")
            };
            let subnet = b.subnet_place(&name, subnet_with_ports(port_count, self.long_names));
            if let Some(g) = self.subnet_groups.get(s_idx).copied().flatten()
                && g < group_refs.len()
            {
                b.in_group(group_refs[g], subnet);
            }
            for p in 0..port_count {
                let pname = if self.long_names {
                    format!("Port Window {p}")
                } else {
                    format!("Port{p}")
                };
                let port = b.port_of::<u32>(subnet, &pname);
                u32_places.push(port);
            }
        }

        let assign_group = |tb: &mut petritype::TransitionBuilder<'_>, group: Option<usize>| {
            if let Some(g) = group
                && g < group_refs.len()
            {
                tb.group(group_refs[g]);
            }
        };

        for (t_idx, spec) in self.transitions.iter().enumerate() {
            let t_name = if self.long_names {
                format!("Transition Step Number {t_idx}")
            } else {
                format!("T{t_idx}")
            };
            match *spec {
                TransitionSpec::Isolated { group } => {
                    let mut tb = b.transition(&t_name, (), (), || ());
                    assign_group(&mut tb, group);
                }
                TransitionSpec::Source { out, group } => {
                    if u32_places.is_empty() {
                        let mut tb = b.transition(&t_name, (), (), || ());
                        assign_group(&mut tb, group);
                    } else {
                        let out_p = u32_places[out % u32_places.len()];
                        let mut tb = b.transition(&t_name, (), (out_p.named("out"),), || (1_u32,));
                        assign_group(&mut tb, group);
                    }
                }
                TransitionSpec::Single {
                    kind,
                    input,
                    out,
                    group,
                } => {
                    if u32_places.is_empty() {
                        let mut tb = b.transition(&t_name, (), (), || ());
                        assign_group(&mut tb, group);
                        continue;
                    }
                    let in_p = u32_places[input % u32_places.len()];
                    let out_p = out.map(|idx| u32_places[idx % u32_places.len()]);
                    match (kind, out_p) {
                        (SingleInputKind::Take, Some(op)) => {
                            let mut tb = b.transition(
                                &t_name,
                                (TakeArc::new(in_p).named("a"),),
                                (op.named("o").passing_on("a"),),
                                |a: Lent<u32>| (a.pass_on(),),
                            );
                            assign_group(&mut tb, group);
                        }
                        (SingleInputKind::Take, None) => {
                            let mut tb = b.transition(
                                &t_name,
                                (TakeArc::new(in_p).named("a"),),
                                (),
                                |_: Lent<u32>| (),
                            );
                            assign_group(&mut tb, group);
                        }
                        (SingleInputKind::TakeTwo, Some(op)) => {
                            let mut tb = b.transition(
                                &t_name,
                                (TakeArc::new(in_p).list_of(2).named("a"),),
                                (op.named("o"),),
                                |_: Vec<Lent<u32>>| (1_u32,),
                            );
                            assign_group(&mut tb, group);
                        }
                        (SingleInputKind::TakeTwo, None) => {
                            let mut tb = b.transition(
                                &t_name,
                                (TakeArc::new(in_p).list_of(2).named("a"),),
                                (),
                                |_: Vec<Lent<u32>>| (),
                            );
                            assign_group(&mut tb, group);
                        }
                        (SingleInputKind::Read, Some(op)) => {
                            let mut tb = b.transition(
                                &t_name,
                                (ReadArc::new(in_p).named("a"),),
                                (op.named("o"),),
                                |v: &u32| (*v,),
                            );
                            assign_group(&mut tb, group);
                        }
                        (SingleInputKind::Read, None) => {
                            let mut tb = b.transition(
                                &t_name,
                                (ReadArc::new(in_p).named("a"),),
                                (),
                                |_: &u32| (),
                            );
                            assign_group(&mut tb, group);
                        }
                        (SingleInputKind::Inhibit, Some(op)) => {
                            let mut tb = b.transition(&t_name, (), (op.named("o"),), || (1_u32,));
                            tb.inhibitor(InhibitorArc::new(in_p).named("a"));
                            assign_group(&mut tb, group);
                        }
                        (SingleInputKind::Inhibit, None) => {
                            let mut tb = b.transition(&t_name, (), (), || ());
                            tb.inhibitor(InhibitorArc::new(in_p).named("a"));
                            assign_group(&mut tb, group);
                        }
                        (SingleInputKind::Reset, Some(op)) => {
                            let mut tb = b.transition(
                                &t_name,
                                (ResetArc::new(in_p).named("a"),),
                                (op.named("o"),),
                                |_: Vec<Lent<u32>>| (1_u32,),
                            );
                            assign_group(&mut tb, group);
                        }
                        (SingleInputKind::Reset, None) => {
                            let mut tb = b.transition(
                                &t_name,
                                (ResetArc::new(in_p).named("a"),),
                                (),
                                |_: Vec<Lent<u32>>| (),
                            );
                            assign_group(&mut tb, group);
                        }
                        (SingleInputKind::Survey, Some(op)) => {
                            let mut tb = b.transition(
                                &t_name,
                                (SurveyArc::new(in_p).named("a"),),
                                (op.named("o"),),
                                |_: Vec<&u32>| (1_u32,),
                            );
                            assign_group(&mut tb, group);
                        }
                        (SingleInputKind::Survey, None) => {
                            let mut tb = b.transition(
                                &t_name,
                                (SurveyArc::new(in_p).named("a"),),
                                (),
                                |_: Vec<&u32>| (),
                            );
                            assign_group(&mut tb, group);
                        }
                    }
                }
                TransitionSpec::Pair {
                    kind,
                    a,
                    b: b_idx,
                    out1,
                    out2,
                    group,
                } => {
                    if u32_places.is_empty() {
                        let mut tb = b.transition(&t_name, (), (), || ());
                        assign_group(&mut tb, group);
                        continue;
                    }
                    let pa = u32_places[a % u32_places.len()];
                    let pb = u32_places[b_idx % u32_places.len()];
                    let o1 = out1.map(|idx| u32_places[idx % u32_places.len()]);
                    let o2 = out2.map(|idx| u32_places[idx % u32_places.len()]);
                    // Two output arcs into one place: the second passes on
                    // the take `a`, so that each carries something else; where
                    // `a` reads, the second is dropped.
                    let into_one = o2.is_some() && o2.map(|p| p.id()) == o1.map(|q| q.id());
                    if let (true, Some(p1), Some(p2)) = (into_one, o1, o2)
                        && !matches!(kind, PairInputKind::ReadSurvey)
                    {
                        let outputs = (p1.named("o1"), p2.named("o2").passing_on("a"));
                        let mut tb = match kind {
                            PairInputKind::TakeTake => b.transition(
                                &t_name,
                                (TakeArc::new(pa).named("a"), TakeArc::new(pb).named("b")),
                                outputs,
                                |x: Lent<u32>, y: Lent<u32>| (*y, x.pass_on()),
                            ),
                            PairInputKind::TakeRead => b.transition(
                                &t_name,
                                (TakeArc::new(pa).named("a"), ReadArc::new(pb).named("b")),
                                outputs,
                                |x: Lent<u32>, y: &u32| (*y, x.pass_on()),
                            ),
                            PairInputKind::TakeInhibit => {
                                let mut tb = b.transition(
                                    &t_name,
                                    (TakeArc::new(pa).named("a"),),
                                    outputs,
                                    |x: Lent<u32>| (1_u32, x.pass_on()),
                                );
                                tb.inhibitor(InhibitorArc::new(pb).named("b"));
                                tb
                            }
                            _ => b.transition(
                                &t_name,
                                (TakeArc::new(pa).named("a"), ResetArc::new(pb).named("b")),
                                outputs,
                                |x: Lent<u32>, _: Vec<Lent<u32>>| (1_u32, x.pass_on()),
                            ),
                        };
                        assign_group(&mut tb, group);
                        continue;
                    }
                    let o2 = o2.filter(|_| !into_one);

                    // Any input arcs may share a place, which exercises
                    // multi-edge fanning between two nodes for every kind.
                    match (kind, o1, o2) {
                        (PairInputKind::TakeTake, Some(p1), Some(p2)) => {
                            let mut tb = b.transition(
                                &t_name,
                                (TakeArc::new(pa).named("a"), TakeArc::new(pb).named("b")),
                                (p1.named("o1"), p2.named("o2")),
                                |x: Lent<u32>, y: Lent<u32>| (*x, *y),
                            );
                            assign_group(&mut tb, group);
                        }
                        (PairInputKind::TakeTake, Some(p1), None) => {
                            let mut tb = b.transition(
                                &t_name,
                                (TakeArc::new(pa).named("a"), TakeArc::new(pb).named("b")),
                                (p1.named("o1"),),
                                |x: Lent<u32>, _: Lent<u32>| (*x,),
                            );
                            assign_group(&mut tb, group);
                        }
                        (PairInputKind::TakeTake, None, _) => {
                            let mut tb = b.transition(
                                &t_name,
                                (TakeArc::new(pa).named("a"), TakeArc::new(pb).named("b")),
                                (),
                                |_: Lent<u32>, _: Lent<u32>| (),
                            );
                            assign_group(&mut tb, group);
                        }
                        (PairInputKind::TakeRead, Some(p1), Some(p2)) => {
                            let mut tb = b.transition(
                                &t_name,
                                (TakeArc::new(pa).named("a"), ReadArc::new(pb).named("b")),
                                (p1.named("o1"), p2.named("o2")),
                                |x: Lent<u32>, y: &u32| (*x, *y),
                            );
                            assign_group(&mut tb, group);
                        }
                        (PairInputKind::TakeRead, Some(p1), None) => {
                            let mut tb = b.transition(
                                &t_name,
                                (TakeArc::new(pa).named("a"), ReadArc::new(pb).named("b")),
                                (p1.named("o1"),),
                                |x: Lent<u32>, _: &u32| (*x,),
                            );
                            assign_group(&mut tb, group);
                        }
                        (PairInputKind::TakeRead, None, _) => {
                            let mut tb = b.transition(
                                &t_name,
                                (TakeArc::new(pa).named("a"), ReadArc::new(pb).named("b")),
                                (),
                                |_: Lent<u32>, _: &u32| (),
                            );
                            assign_group(&mut tb, group);
                        }
                        (PairInputKind::TakeInhibit, Some(p1), Some(p2)) => {
                            let mut tb = b.transition(
                                &t_name,
                                (TakeArc::new(pa).named("a"),),
                                (p1.named("o1"), p2.named("o2")),
                                |x: Lent<u32>| (*x, *x),
                            );
                            tb.inhibitor(InhibitorArc::new(pb).named("b"));
                            assign_group(&mut tb, group);
                        }
                        (PairInputKind::TakeInhibit, Some(p1), None) => {
                            let mut tb = b.transition(
                                &t_name,
                                (TakeArc::new(pa).named("a"),),
                                (p1.named("o1"),),
                                |x: Lent<u32>| (*x,),
                            );
                            tb.inhibitor(InhibitorArc::new(pb).named("b"));
                            assign_group(&mut tb, group);
                        }
                        (PairInputKind::TakeInhibit, None, _) => {
                            let mut tb = b.transition(
                                &t_name,
                                (TakeArc::new(pa).named("a"),),
                                (),
                                |_: Lent<u32>| (),
                            );
                            tb.inhibitor(InhibitorArc::new(pb).named("b"));
                            assign_group(&mut tb, group);
                        }
                        (PairInputKind::TakeReset, Some(p1), Some(p2)) => {
                            let mut tb = b.transition(
                                &t_name,
                                (TakeArc::new(pa).named("a"), ResetArc::new(pb).named("b")),
                                (p1.named("o1"), p2.named("o2")),
                                |x: Lent<u32>, _: Vec<Lent<u32>>| (*x, 1_u32),
                            );
                            assign_group(&mut tb, group);
                        }
                        (PairInputKind::TakeReset, Some(p1), None) => {
                            let mut tb = b.transition(
                                &t_name,
                                (TakeArc::new(pa).named("a"), ResetArc::new(pb).named("b")),
                                (p1.named("o1"),),
                                |x: Lent<u32>, _: Vec<Lent<u32>>| (*x,),
                            );
                            assign_group(&mut tb, group);
                        }
                        (PairInputKind::TakeReset, None, _) => {
                            let mut tb = b.transition(
                                &t_name,
                                (TakeArc::new(pa).named("a"), ResetArc::new(pb).named("b")),
                                (),
                                |_: Lent<u32>, _: Vec<Lent<u32>>| (),
                            );
                            assign_group(&mut tb, group);
                        }
                        (PairInputKind::ReadSurvey, Some(p1), Some(p2)) => {
                            let mut tb = b.transition(
                                &t_name,
                                (ReadArc::new(pa).named("a"), SurveyArc::new(pb).named("b")),
                                (p1.named("o1"), p2.named("o2")),
                                |x: &u32, _: Vec<&u32>| (*x, 1_u32),
                            );
                            assign_group(&mut tb, group);
                        }
                        (PairInputKind::ReadSurvey, Some(p1), None) => {
                            let mut tb = b.transition(
                                &t_name,
                                (ReadArc::new(pa).named("a"), SurveyArc::new(pb).named("b")),
                                (p1.named("o1"),),
                                |x: &u32, _: Vec<&u32>| (*x,),
                            );
                            assign_group(&mut tb, group);
                        }
                        (PairInputKind::ReadSurvey, None, _) => {
                            let mut tb = b.transition(
                                &t_name,
                                (ReadArc::new(pa).named("a"), SurveyArc::new(pb).named("b")),
                                (),
                                |_: &u32, _: Vec<&u32>| (),
                            );
                            assign_group(&mut tb, group);
                        }
                    }
                }
                TransitionSpec::ReachCarried {
                    carried_in,
                    carried_out,
                    cell_a,
                    cell_b,
                    group,
                } => {
                    if carried_places.is_empty() {
                        let mut tb = b.transition(&t_name, (), (), || ());
                        assign_group(&mut tb, group);
                        continue;
                    }
                    let pin = carried_places[carried_in % carried_places.len()];
                    let pout = carried_places[carried_out % carried_places.len()];
                    let name_a = REACH_CELL_NAMES[cell_a % REACH_CELL_NAMES.len()];
                    let mut reaches = vec![Reach::new(name_a).removes(1)];
                    if let Some(cb) = cell_b {
                        let name_b = REACH_CELL_NAMES[cb % REACH_CELL_NAMES.len()];
                        if name_b != name_a {
                            reaches.push(Reach::new(name_b));
                        }
                    }
                    let mut tb = b.transition(
                        &t_name,
                        (TakeArc::new(pin).reaching(reaches).named("carrier"),),
                        (pout.named("out").passing_on("carrier"),),
                        |c: Lent<Net>| -> (PassOn<Net>,) { (c.pass_on(),) },
                    );
                    assign_group(&mut tb, group);
                }
            }
        }

        let net = b.build().expect("generated net builds");
        (net, group_names, first_ordinary_name)
    }
}

// ----- proptest strategies ---------------------------------------------------

fn arb_single_kind() -> impl Strategy<Value = SingleInputKind> {
    prop_oneof![
        Just(SingleInputKind::Take),
        Just(SingleInputKind::TakeTwo),
        Just(SingleInputKind::Read),
        Just(SingleInputKind::Inhibit),
        Just(SingleInputKind::Reset),
        Just(SingleInputKind::Survey),
    ]
}

fn arb_pair_kind() -> impl Strategy<Value = PairInputKind> {
    prop_oneof![
        Just(PairInputKind::TakeTake),
        Just(PairInputKind::TakeRead),
        Just(PairInputKind::TakeInhibit),
        Just(PairInputKind::TakeReset),
        Just(PairInputKind::ReadSurvey),
    ]
}

fn arb_group_opt(num_groups: usize) -> impl Strategy<Value = Option<usize>> {
    if num_groups == 0 {
        Just(None).boxed()
    } else {
        prop_oneof![
            2 => Just(None),
            3 => (0..num_groups).prop_map(Some),
        ]
        .boxed()
    }
}

fn arb_transition(num_groups: usize) -> impl Strategy<Value = TransitionSpec> {
    prop_oneof![
        1 => arb_group_opt(num_groups).prop_map(|group| TransitionSpec::Isolated { group }),
        1 => (0usize..16, arb_group_opt(num_groups))
            .prop_map(|(out, group)| TransitionSpec::Source { out, group }),
        4 => (
            arb_single_kind(),
            0usize..16,
            proptest::option::of(0usize..16),
            arb_group_opt(num_groups),
        )
            .prop_map(|(kind, input, out, group)| TransitionSpec::Single {
                kind,
                input,
                out,
                group,
            }),
        4 => (
            arb_pair_kind(),
            0usize..16,
            0usize..16,
            proptest::option::of(0usize..16),
            proptest::option::of(0usize..16),
            arb_group_opt(num_groups),
        )
            .prop_map(|(kind, a, b, out1, out2, group)| TransitionSpec::Pair {
                kind,
                a,
                b,
                out1,
                out2,
                group,
            }),
        2 => (
            0usize..4,
            0usize..4,
            0usize..4,
            proptest::option::of(0usize..4),
            arb_group_opt(num_groups),
        )
            .prop_map(|(carried_in, carried_out, cell_a, cell_b, group)| {
                TransitionSpec::ReachCarried {
                    carried_in,
                    carried_out,
                    cell_a,
                    cell_b,
                    group,
                }
            }),
    ]
}

fn arb_ghost_mode() -> impl Strategy<Value = GhostMode> {
    prop_oneof![
        4 => Just(GhostMode::None),
        2 => Just(GhostMode::FirstPlace),
        2 => (2usize..=4).prop_map(GhostMode::MinDegree),
    ]
}

fn arb_topology() -> impl Strategy<Value = TopologySpec> {
    (
        0usize..=6,
        0usize..=2,
        proptest::collection::vec(0usize..=3, 0..=2),
        0usize..=3,
    )
        .prop_flat_map(|(num_ordinary, num_carried, subnets, num_groups)| {
            let subnet_count = subnets.len();
            (
                Just(num_ordinary),
                Just(num_carried),
                Just(subnets),
                Just(num_groups),
                proptest::collection::vec(arb_group_opt(num_groups), num_ordinary),
                proptest::collection::vec(arb_group_opt(num_groups), num_carried),
                proptest::collection::vec(arb_group_opt(num_groups), subnet_count),
                proptest::collection::vec(arb_transition(num_groups), 0..=8),
                any::<u8>(),
                arb_ghost_mode(),
                any::<bool>(),
                any::<bool>(),
            )
        })
        .prop_map(
            |(
                num_ordinary,
                num_carried,
                subnets,
                num_groups,
                ordinary_groups,
                carried_groups,
                subnet_groups,
                transitions,
                closed_mask,
                ghost_mode,
                fit_labels,
                long_names,
            )| TopologySpec {
                num_ordinary,
                num_carried,
                subnets,
                num_groups,
                ordinary_groups,
                carried_groups,
                subnet_groups,
                transitions,
                closed_mask,
                ghost_mode,
                fit_labels,
                long_names,
            },
        )
}

// ----- geometry helpers & invariant checker ----------------------------------

const EPS: f32 = 1e-3;

fn point_finite(p: Point) -> bool {
    p.x.is_finite() && p.y.is_finite()
}

fn bounds_valid(b: Bounds) -> bool {
    point_finite(b.min)
        && point_finite(b.max)
        && b.min.x <= b.max.x + EPS
        && b.min.y <= b.max.y + EPS
}

/// Whether two axis-aligned boxes strictly overlap (beyond `EPS` tolerance).
fn strictly_overlaps(a: Bounds, b: Bounds) -> bool {
    a.min.x + EPS < b.max.x
        && b.min.x + EPS < a.max.x
        && a.min.y + EPS < b.max.y
        && b.min.y + EPS < a.max.y
}

fn bounds_contains_box(outer: Bounds, inner: Bounds) -> bool {
    outer.min.x <= inner.min.x + EPS
        && outer.max.x + EPS >= inner.max.x
        && outer.min.y <= inner.min.y + EPS
        && outer.max.y + EPS >= inner.max.y
}

fn check_layout_invariants(
    net: &Net,
    layout: &Layout,
    all_groups: &[String],
) -> Result<(), TestCaseError> {
    // 1. Collect expected groups that actually have members.
    let mut non_empty_groups: BTreeSet<&str> = BTreeSet::new();
    let mut place_info: HashMap<PlaceId, (bool, Option<PlaceId>, Option<&str>)> = HashMap::new();
    for (id, info) in net.places() {
        place_info.insert(id, (info.subnet, info.port_of, info.group));
        if info.port_of.is_none()
            && let Some(g) = info.group
        {
            non_empty_groups.insert(g);
        }
    }
    for (_, info) in net.transitions() {
        if let Some(g) = info.group {
            non_empty_groups.insert(g);
        }
    }

    // 2. Check group totality, no duplicates, and open/closed consistency.
    let drawn_groups: Vec<&str> = layout.group_names().collect();
    let drawn_group_set: BTreeSet<&str> = drawn_groups.iter().copied().collect();
    prop_assert_eq!(
        drawn_groups.len(),
        drawn_group_set.len(),
        "duplicate group names in layout: {:?}",
        drawn_groups
    );
    prop_assert_eq!(
        drawn_group_set,
        non_empty_groups,
        "layout.group_names() must match exactly the non-empty groups of the net"
    );

    let mut open_frames: Vec<(&str, Bounds)> = Vec::new();
    let mut closed_boxes: Vec<(&str, Bounds)> = Vec::new();
    for &g in &drawn_groups {
        let closed = layout.is_group_closed(g);
        match (closed, layout.group_bounds(g), layout.group_box(g)) {
            (false, Some(frame), None) => {
                prop_assert!(
                    bounds_valid(frame),
                    "invalid open group frame {g}: {frame:?}"
                );
                open_frames.push((g, frame));
            }
            (true, None, Some(gbox)) => {
                prop_assert!(point_finite(gbox.centre), "non-finite group box centre {g}");
                prop_assert!(
                    point_finite(gbox.size) && gbox.size.x > 0.0 && gbox.size.y > 0.0,
                    "invalid group box size {g}: {:?}",
                    gbox.size
                );
                let rect = gbox.bounds();
                prop_assert!(bounds_valid(rect), "invalid group box bounds {g}: {rect:?}");
                prop_assert!(
                    rect.contains(gbox.title.center()),
                    "group {g} title outside box"
                );
                prop_assert!(
                    rect.contains(gbox.count.center()),
                    "group {g} count outside box"
                );
                closed_boxes.push((g, rect));
            }
            other => {
                prop_assert!(
                    false,
                    "inconsistent open/closed state for group {g}: {other:?}"
                );
            }
        }
    }
    // Unused declared groups must have neither bounds nor box.
    for g in all_groups {
        if !drawn_groups.contains(&g.as_str()) {
            prop_assert!(layout.group_bounds(g).is_none());
            prop_assert!(layout.group_box(g).is_none());
            prop_assert!(!layout.is_group_closed(g));
        }
    }

    // Open group frames must not overlap each other.
    for i in 0..open_frames.len() {
        for j in (i + 1)..open_frames.len() {
            prop_assert!(
                !strictly_overlaps(open_frames[i].1, open_frames[j].1),
                "open group frames {:?} and {:?} overlap: {:?} vs {:?}",
                open_frames[i].0,
                open_frames[j].0,
                open_frames[i].1,
                open_frames[j].1
            );
        }
    }

    // 3. Check totality & consistency of every place and transition, and collect
    //    top-level shapes + per-block (rank, order) pairs.
    let mut top_level_shapes: Vec<(String, Point, Bounds)> = Vec::new();
    let mut block_cells: HashSet<(Option<String>, usize, usize)> = HashSet::new();

    for &(g, rect) in &closed_boxes {
        top_level_shapes.push((format!("group:{g}"), rect.center(), rect));
    }

    for (id, info) in net.places() {
        let node = LayoutNode::Place(id);
        let expected_group = match info.port_of {
            Some(subnet) => place_info.get(&subnet).and_then(|t| t.2),
            None => info.group,
        };
        prop_assert_eq!(layout.group_of(node), expected_group);

        if let Some(hidden_group) = layout.hidden_in(node) {
            prop_assert!(
                layout.is_group_closed(hidden_group),
                "hidden place {id:?} in non-closed group {hidden_group}"
            );
            prop_assert_eq!(layout.placement(node), None);
            prop_assert_eq!(layout.position_of_place(id), None);
            prop_assert_eq!(layout.radius_of_place(id), None);
            prop_assert!(layout.subnet_box(id).is_none());
            prop_assert!(layout.reach_cells(id).is_empty());
            continue;
        }

        if let Some(subnet) = info.port_of {
            prop_assert_eq!(
                layout.placement(node),
                None,
                "port {:?} should not have a top-level placement",
                id
            );
            let pos = layout.position_of_place(id);
            prop_assert!(pos.is_some(), "visible port {:?} missing position", id);
            let pos = pos.unwrap();
            prop_assert!(point_finite(pos), "non-finite port position: {:?}", pos);
            prop_assert_eq!(layout.radius_of_place(id), Some(layout.port_radius));
            let sbox = layout.subnet_box(subnet);
            prop_assert!(sbox.is_some(), "port {:?} missing parent subnet box", id);
            let sbox = sbox.unwrap();
            let matching_ports: Vec<_> = sbox.ports.iter().filter(|pc| pc.place == id).collect();
            prop_assert_eq!(
                matching_ports.len(),
                1,
                "port {:?} must appear exactly once in subnet box",
                id
            );
            prop_assert_eq!(matching_ports[0].centre, pos);
            prop_assert!(
                sbox.bounds().contains(pos),
                "port {id:?} centre {pos:?} outside subnet box {:?}",
                sbox.bounds()
            );
        } else if info.subnet {
            let placement = layout.placement(node);
            prop_assert!(
                placement.is_some(),
                "visible subnet place {id:?} missing placement"
            );
            let placement = placement.unwrap();
            prop_assert!(point_finite(placement.position));
            prop_assert_eq!(layout.position_of_place(id), Some(placement.position));
            prop_assert_eq!(layout.radius_of_place(id), None);

            let key = (
                expected_group.map(str::to_owned),
                placement.rank,
                placement.order,
            );
            prop_assert!(
                block_cells.insert(key.clone()),
                "duplicate (block, rank, order) {key:?} for subnet {id:?}"
            );

            let sbox = layout.subnet_box(id);
            prop_assert!(sbox.is_some(), "subnet place {id:?} missing SubnetBox");
            let sbox = sbox.unwrap();
            prop_assert_eq!(sbox.centre, placement.position);
            prop_assert!(point_finite(sbox.size) && sbox.size.x > 0.0 && sbox.size.y > 0.0);
            let rect = sbox.bounds();
            prop_assert!(bounds_valid(rect));
            prop_assert!(rect.contains(sbox.title.center()));
            prop_assert!(rect.contains(sbox.count.center()));

            // Distinct port circles inside the subnet box must not overlap.
            for i in 0..sbox.ports.len() {
                for j in (i + 1)..sbox.ports.len() {
                    let a = &sbox.ports[i];
                    let b = &sbox.ports[j];
                    prop_assert_ne!(a.place, b.place);
                    let dist = a.centre.distance(b.centre);
                    prop_assert!(
                        dist + EPS >= a.radius + b.radius,
                        "port circles overlap inside subnet {id:?}: dist={dist}"
                    );
                }
            }

            if let Some(g) = expected_group {
                let frame = layout.group_bounds(g).unwrap();
                prop_assert!(
                    bounds_contains_box(frame, rect),
                    "subnet {id:?} outside open group {g} frame"
                );
            }
            top_level_shapes.push((format!("subnet:{id:?}"), placement.position, rect));
        } else {
            let placement = layout.placement(node);
            prop_assert!(
                placement.is_some(),
                "visible ordinary place {id:?} missing placement"
            );
            let placement = placement.unwrap();
            prop_assert!(point_finite(placement.position));
            prop_assert_eq!(layout.position_of_place(id), Some(placement.position));
            prop_assert_eq!(layout.radius_of_place(id), Some(layout.place_radius));

            let key = (
                expected_group.map(str::to_owned),
                placement.rank,
                placement.order,
            );
            prop_assert!(
                block_cells.insert(key.clone()),
                "duplicate (block, rank, order) {key:?} for place {id:?}"
            );

            let rect = Bounds::from_center_half_size(
                placement.position,
                Point::new(layout.place_radius, layout.place_radius),
            );
            if let Some(g) = expected_group {
                let frame = layout.group_bounds(g).unwrap();
                prop_assert!(
                    bounds_contains_box(frame, rect),
                    "place {id:?} outside open group {g} frame"
                );
            }
            top_level_shapes.push((format!("place:{id:?}"), placement.position, rect));

            // Check reach cells on this place, if any.
            let cells = layout.reach_cells(id);
            let mut seen_cell_names = HashSet::new();
            for cell in cells {
                prop_assert!(point_finite(cell.centre));
                prop_assert_eq!(cell.radius, layout.port_radius);
                prop_assert!(
                    seen_cell_names.insert(cell.name.as_str()),
                    "duplicate reach cell name {} on place {id:?}",
                    cell.name
                );
                prop_assert_eq!(layout.reach_cell(id, &cell.name), Some(cell));
                if let Some(label) = cell.label {
                    prop_assert!(bounds_valid(label));
                }
            }
        }
    }

    for (id, info) in net.transitions() {
        let node = LayoutNode::Transition(id);
        prop_assert_eq!(layout.group_of(node), info.group);

        if let Some(hidden_group) = layout.hidden_in(node) {
            prop_assert!(layout.is_group_closed(hidden_group));
            prop_assert_eq!(layout.placement(node), None);
            prop_assert_eq!(layout.position_of_transition(id), None);
            continue;
        }

        let placement = layout.placement(node);
        prop_assert!(
            placement.is_some(),
            "visible transition {id:?} missing placement"
        );
        let placement = placement.unwrap();
        prop_assert!(point_finite(placement.position));
        prop_assert_eq!(layout.position_of_transition(id), Some(placement.position));

        let key = (
            info.group.map(str::to_owned),
            placement.rank,
            placement.order,
        );
        prop_assert!(
            block_cells.insert(key.clone()),
            "duplicate (block, rank, order) {key:?} for transition {id:?}"
        );

        let rect = Bounds::from_center_half_size(placement.position, layout.transition_size / 2.0);
        if let Some(g) = info.group {
            let frame = layout.group_bounds(g).unwrap();
            prop_assert!(
                bounds_contains_box(frame, rect),
                "transition {id:?} outside open group {g} frame"
            );
        }
        top_level_shapes.push((format!("transition:{id:?}"), placement.position, rect));
    }

    // 4. Non-overlap between all distinct visible top-level nodes & closed group boxes.
    for i in 0..top_level_shapes.len() {
        for j in (i + 1)..top_level_shapes.len() {
            let (name_a, pos_a, box_a) = &top_level_shapes[i];
            let (name_b, pos_b, box_b) = &top_level_shapes[j];
            prop_assert!(
                pos_a.distance(*pos_b) > EPS,
                "nodes {name_a} and {name_b} share coordinates {pos_a:?}"
            );
            prop_assert!(
                !strictly_overlaps(*box_a, *box_b),
                "nodes {name_a} ({box_a:?}) and {name_b} ({box_b:?}) overlap"
            );
        }
    }

    // 5. Edge / arc consistency: counts, endpoints, ranking, back-arcs, merged arrows, ghosts.
    let mut expected_arc_counts: HashMap<(LayoutNode, LayoutNode), usize> = HashMap::new();
    for arc in net.arcs() {
        let (from, to, place_id) = match arc {
            ArcInfo::Input {
                place, transition, ..
            } => (
                LayoutNode::Place(place),
                LayoutNode::Transition(transition),
                place,
            ),
            ArcInfo::Output {
                transition, place, ..
            } => (
                LayoutNode::Transition(transition),
                LayoutNode::Place(place),
                place,
            ),
            _ => continue,
        };
        *expected_arc_counts.entry((from, to)).or_default() += 1;

        let hidden_from = layout.hidden_in(from);
        let hidden_to = layout.hidden_in(to);
        match (hidden_from, hidden_to) {
            (Some(gf), Some(gt)) if gf == gt => {
                // Wholly inside one closed group: not drawn and no merged arrow.
                prop_assert!(layout.merged_arrow_for(from, to).is_none());
            }
            (Some(_), _) | (_, Some(_)) => {
                let arrow = layout.merged_arrow_for(from, to);
                prop_assert!(
                    arrow.is_some(),
                    "arc {from:?} -> {to:?} crosses a closed group boundary without a merged arrow"
                );
                let arrow = arrow.unwrap();
                prop_assert!(arrow.arcs.contains(&(from, to)));
            }
            (None, None) => {
                prop_assert!(layout.merged_arrow_for(from, to).is_none());
                let pos_from = layout.position_of(from);
                let pos_to = layout.position_of(to);
                prop_assert!(pos_from.is_some() && pos_to.is_some());
                let (a, b) = (pos_from.unwrap(), pos_to.unwrap());
                let count = layout.arcs_between(from, to);
                prop_assert!(count >= 1);
                for nth in 0..count {
                    prop_assert!(point_finite(layout.fan(a, b, nth, count)));
                }

                // Forward same-block non-ghosted arcs must strictly increase rank.
                let same_block = layout.group_of(from) == layout.group_of(to);
                if same_block && !layout.is_ghosted(place_id) && !layout.is_back_arc(from, to) {
                    let placement_of = |node: LayoutNode| match node {
                        LayoutNode::Place(p) => match place_info.get(&p).and_then(|t| t.1) {
                            Some(subnet) => layout.placement(LayoutNode::Place(subnet)),
                            None => layout.placement(node),
                        },
                        LayoutNode::Transition(_) => layout.placement(node),
                    };
                    if let (Some(pf), Some(pt)) = (placement_of(from), placement_of(to)) {
                        prop_assert!(
                            pt.rank > pf.rank,
                            "non-back same-block arc {from:?} (rank {}) -> {to:?} (rank {}) did not increase rank",
                            pf.rank,
                            pt.rank
                        );
                    }
                }
            }
        }
    }

    for (&(from, to), &expected) in &expected_arc_counts {
        prop_assert_eq!(layout.arcs_between(from, to), expected);
    }

    for (from, to) in layout.back_arcs() {
        prop_assert!(layout.is_back_arc(from, to));
        prop_assert!(
            layout.position_of(from).is_some() && layout.position_of(to).is_some(),
            "back arc {from:?} -> {to:?} references unpositioned node"
        );
    }

    for arrow in layout.merged_arrows() {
        prop_assert!(!arrow.arcs.is_empty(), "empty merged arrow: {arrow:?}");
        for end in [&arrow.from, &arrow.to] {
            match end {
                ArrowEnd::Node(node) => {
                    prop_assert!(
                        layout.position_of(*node).is_some(),
                        "merged arrow endpoint {node:?} has no position"
                    );
                }
                ArrowEnd::Group(name) => {
                    prop_assert!(
                        layout.group_box(name).is_some(),
                        "merged arrow endpoint group {name} has no box"
                    );
                }
            }
        }
    }

    for (place, transition, side) in layout.ghosts() {
        prop_assert!(layout.is_ghosted(place));
        let pos = layout.ghost_position(place, transition, side);
        prop_assert!(pos.is_some_and(point_finite));
    }
    for (place, group, side) in layout.group_ghosts() {
        prop_assert!(layout.is_ghosted(place));
        let pos = layout.group_ghost_position(place, group, side);
        prop_assert!(pos.is_some_and(point_finite));
    }

    // 6. Overall bounds must be `None` iff empty, otherwise finite and enclosing
    //    every visible node, closed group box, reach cell, and ghost.
    let has_anything = !top_level_shapes.is_empty();
    match layout.bounds() {
        None => {
            prop_assert!(!has_anything, "bounds() is None for non-empty layout");
            prop_assert_eq!(layout.rank_count(), 0);
        }
        Some(overall) => {
            prop_assert!(has_anything, "bounds() is Some for empty layout");
            prop_assert!(bounds_valid(overall), "invalid overall bounds: {overall:?}");
            for (name, _, rect) in &top_level_shapes {
                prop_assert!(
                    bounds_contains_box(overall, *rect),
                    "overall bounds {overall:?} does not contain {name} ({rect:?})"
                );
            }
            for (place, transition, side) in layout.ghosts() {
                let at = layout.ghost_position(place, transition, side).unwrap();
                let r = layout.ghost_radius;
                let grect = Bounds::from_center_half_size(at, Point::new(r, r));
                prop_assert!(bounds_contains_box(overall, grect));
            }
        }
    }

    Ok(())
}

// ----- property tests --------------------------------------------------------

proptest! {
    #![proptest_config(config(64))]

    /// Property A: random net topologies across both `Direction` variants,
    /// open/closed groups, ghosting, subnets, and reaches obey totality,
    /// non-overlap, edge validity, finiteness, and determinism.
    #[test]
    fn layout_random_net_topologies(spec in arb_topology()) {
        let (net, group_names, first_ordinary) = spec.build();

        let closed: Vec<String> = group_names
            .iter()
            .enumerate()
            .filter(|(idx, _)| (spec.closed_mask & (1_u8 << (*idx % 8))) != 0)
            .map(|(_, name)| name.clone())
            .collect();

        let ghosting = match spec.ghost_mode {
            GhostMode::None => Ghosting::default(),
            GhostMode::FirstPlace => match first_ordinary {
                Some(name) => Ghosting::named([name]),
                None => Ghosting::default(),
            },
            GhostMode::MinDegree(d) => Ghosting::default().with_min_degree(d),
        };

        for direction in [Direction::TopDown, Direction::LeftRight] {
            let make_layout = || {
                let mut layout = Layout::default()
                    .with_direction(direction)
                    .with_closed(closed.iter().cloned())
                    .with_ghosting(ghosting.clone());
                layout.fit_labels = spec.fit_labels;
                layout
            };

            let mut first = make_layout();
            first.compute(&net);
            check_layout_invariants(&net, &first, &group_names)?;

            // Determinism: a fresh Layout produces an identical result.
            let mut second = make_layout();
            second.compute(&net);
            prop_assert_eq!(&first, &second, "layout computation must be deterministic");

            // Reusing an existing Layout clears previous state cleanly.
            let mut reused = make_layout();
            reused.compute(&net);
            reused.direction = match direction {
                Direction::TopDown => Direction::LeftRight,
                Direction::LeftRight => Direction::TopDown,
            };
            reused.compute(&net);
            reused.direction = direction;
            reused.compute(&net);
            prop_assert_eq!(&first, &reused, "recomputing in place must match fresh layout");
        }

        // Also exercise `compute_from` and `compute_subgraph` for totality and determinism.
        let place_ids: Vec<PlaceId> = net.places().map(|(id, _)| id).collect();
        let transition_ids: Vec<TransitionId> = net.transitions().map(|(id, _)| id).collect();
        let arcs: Vec<ArcInfo> = net.arcs().collect();

        let mut from_a = Layout::default();
        from_a.compute_from(place_ids.iter().copied(), transition_ids.iter().copied(), arcs.clone());
        let mut from_b = Layout::default();
        from_b.compute_from(place_ids.iter().copied(), transition_ids.iter().copied(), arcs.clone());
        prop_assert_eq!(&from_a, &from_b);
        for &id in &place_ids {
            prop_assert!(from_a.position_of_place(id).is_some_and(point_finite));
        }
        for &id in &transition_ids {
            prop_assert!(from_a.position_of_transition(id).is_some_and(point_finite));
        }

        if !group_names.is_empty() {
            let group_refs: Vec<&str> = group_names.iter().map(String::as_str).collect();
            let focus_len = (usize::from(spec.closed_mask) % group_refs.len()) + 1;
            let focus = &group_refs[..focus_len];
            let layout_places: Vec<LayoutPlace> = net.places().map(LayoutPlace::from).collect();
            let layout_transitions: Vec<LayoutTransition> =
                net.transitions().map(LayoutTransition::from).collect();
            let mut sub_a = Layout::default().with_ghosting(ghosting.clone());
            sub_a.compute_subgraph(
                layout_places.clone(),
                layout_transitions.clone(),
                arcs.clone(),
                arcs.clone(),
                &group_refs,
                Some(focus),
            );
            let mut sub_b = Layout::default().with_ghosting(ghosting);
            sub_b.compute_subgraph(
                layout_places,
                layout_transitions,
                arcs.clone(),
                arcs,
                &group_refs,
                Some(focus),
            );
            prop_assert_eq!(&sub_a, &sub_b);
            if let Some(b) = sub_a.bounds() {
                prop_assert!(bounds_valid(b));
            }
        }
    }

    /// Bad or non-finite knobs are sanitized to finite non-negative defaults
    /// and never produce `NaN` or infinite coordinates.
    #[test]
    fn layout_sanitizes_non_finite_knobs(
        knobs in prop::array::uniform11(prop_oneof![
            Just(f32::NAN),
            Just(f32::INFINITY),
            Just(f32::NEG_INFINITY),
            Just(-10.0_f32),
            Just(-0.0_f32),
            Just(0.0_f32),
            0.0_f32..300.0_f32,
        ]),
        direction in prop_oneof![Just(Direction::TopDown), Just(Direction::LeftRight)],
    ) {
        let mut b = NetBuilder::new();
        let p0 = b.place::<u32>("In");
        let p1 = b.place::<u32>("Out");
        b.transition(
            "Step",
            (TakeArc::new(p0).named("in"),),
            (p1.named("out").passing_on("in"),),
            |x: Lent<u32>| (x.pass_on(),),
        );
        let net = b.build().expect("net builds");

        let mut layout = Layout::default().with_direction(direction);
        layout.rank_sep = knobs[0];
        layout.node_sep = knobs[1];
        layout.place_radius = knobs[2];
        layout.token_radius = knobs[3];
        layout.transition_size = Point::new(knobs[4], knobs[5]);
        layout.group_gap = knobs[6];
        layout.ghost_radius = knobs[7];
        layout.ghost_sep = knobs[8];
        layout.ghost_gap = knobs[9];
        layout.port_radius = knobs[10];
        layout.compute(&net);

        let sanitized = [
            layout.rank_sep,
            layout.node_sep,
            layout.place_radius,
            layout.token_radius,
            layout.transition_size.x,
            layout.transition_size.y,
            layout.group_gap,
            layout.ghost_radius,
            layout.ghost_sep,
            layout.ghost_gap,
            layout.port_radius,
        ];
        for v in sanitized {
            prop_assert!(v.is_finite() && v >= 0.0, "unsanitized knob value {v}");
        }
        let bounds = layout.bounds().expect("non-empty net has bounds");
        prop_assert!(bounds_valid(bounds));
    }
}

#[test]
fn empty_net_layouts_cleanly_in_both_directions() {
    let net = NetBuilder::new().build().expect("empty net builds");
    for direction in [Direction::TopDown, Direction::LeftRight] {
        let mut layout = Layout::default().with_direction(direction);
        layout.compute(&net);
        assert_eq!(layout.bounds(), None);
        assert_eq!(layout.rank_count(), 0);
        assert_eq!(layout.group_names().count(), 0);
        assert_eq!(layout.merged_arrows().count(), 0);
        assert_eq!(layout.back_arcs().count(), 0);
    }
}

#[cfg(feature = "serde")]
mod serde_props {
    use std::collections::BTreeMap;

    use super::*;

    fn arb_direction() -> impl Strategy<Value = Direction> {
        prop_oneof![Just(Direction::TopDown), Just(Direction::LeftRight)]
    }

    fn arb_layout_node() -> impl Strategy<Value = LayoutNode> {
        prop_oneof![
            any::<u32>().prop_map(|id| LayoutNode::Place(PlaceId::new(id))),
            any::<u32>().prop_map(|id| LayoutNode::Transition(TransitionId::new(id))),
        ]
    }

    proptest! {
        #![proptest_config(config(64))]

        /// Property B: `Direction` and `LayoutNode` round-trip through JSON
        /// with exact equality and expected snake_case wire shapes.
        #[test]
        fn layout_serde_roundtrip(
            direction in arb_direction(),
            node in arb_layout_node(),
            grid in proptest::collection::btree_map(
                proptest::string::string_regex("[a-z0-9_]{1,8}").unwrap(),
                arb_layout_node(),
                0..=8,
            ),
        ) {
            let dir_json = serde_json::to_string(&direction).expect("direction serializes");
            match direction {
                Direction::TopDown => prop_assert_eq!(dir_json.as_str(), "\"top_down\""),
                Direction::LeftRight => prop_assert_eq!(dir_json.as_str(), "\"left_right\""),
            }
            let dir_back: Direction =
                serde_json::from_str(&dir_json).expect("direction deserializes");
            prop_assert_eq!(dir_back, direction);

            let node_json = serde_json::to_string(&node).expect("node serializes");
            let node_value: serde_json::Value =
                serde_json::from_str(&node_json).expect("node json parses");
            match node {
                LayoutNode::Place(id) => {
                    prop_assert_eq!(node_value, serde_json::json!({"place": id.index()}));
                }
                LayoutNode::Transition(id) => {
                    prop_assert_eq!(node_value, serde_json::json!({"transition": id.index()}));
                }
            }
            let node_back: LayoutNode =
                serde_json::from_str(&node_json).expect("node deserializes");
            prop_assert_eq!(node_back, node);

            let map_json = serde_json::to_string(&grid).expect("map serializes");
            let map_back: BTreeMap<String, LayoutNode> =
                serde_json::from_str(&map_json).expect("map deserializes");
            prop_assert_eq!(map_back, grid);
        }
    }
}
