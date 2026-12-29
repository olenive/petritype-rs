//! Stage 1 property tests: binding search, enabling degree, place limits,
//! and batch bindings compared against a brute-force reference oracle.
//!
//! The reference oracle linearly scans every place, forms the full Cartesian
//! product of candidate combinations in declaration order and oldest-first
//! lexicographic order without indexing, group splitting, or early pruning,
//! and checks shared-place distinctness, `same_key`, guards, and limits on
//! each complete tuple.

use proptest::prelude::*;

use petritype::{
    Does, Event, Filter, Guard, InhibitorArc, InputToken, Launch, Lent, Net, NetBuilder, NetError,
    Out, OutputArc, OutputArcRef, Parameter, PassOn, PlaceId, PlaceRef, Placement,
    PlacementFunction, ReadArc, ResetArc, SurveyArc, TakeArc, TokenId, TransitionBuilder,
    TransitionId,
};

use crate::common::seeded;

// ----- shared token and parameter types --------------------------------------

const ZONES: [&str; 3] = ["a", "b", "c"];

/// Keyed token covering all four key kinds: optional string (`zone`), integer
/// (`weight`), optional integer (`tag`), boolean (`urgent`), and float (`score`).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Item {
    zone: Option<&'static str>,
    weight: i64,
    tag: Option<i64>,
    urgent: bool,
    /// Stored as half-steps so `Item` is `Eq`; the `"score"` key is `score_half * 0.5`.
    score_half: i32,
}

impl Item {
    fn score(&self) -> f64 {
        f64::from(self.score_half) * 0.5
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParamState {
    gate: bool,
    min_weight: i64,
    target_zone: Option<&'static str>,
    threshold: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KeyField {
    Zone,
    Weight,
    Tag,
    Urgent,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum OracleKeyVal {
    Str(&'static str),
    Int(i64),
    Bool(bool),
}

impl Item {
    fn key_value(&self, field: KeyField) -> Option<OracleKeyVal> {
        match field {
            KeyField::Zone => self.zone.map(OracleKeyVal::Str),
            KeyField::Weight => Some(OracleKeyVal::Int(self.weight)),
            KeyField::Tag => self.tag.map(OracleKeyVal::Int),
            KeyField::Urgent => Some(OracleKeyVal::Bool(self.urgent)),
        }
    }

    fn key_name(field: KeyField) -> &'static str {
        match field {
            KeyField::Zone => "zone",
            KeyField::Weight => "weight",
            KeyField::Tag => "tag",
            KeyField::Urgent => "urgent",
        }
    }
}

fn declare_item_place(b: &mut NetBuilder, name: &str) -> PlaceRef<Item> {
    let p = b.place::<Item>(name);
    b.key(p, "zone", |item: &Item| item.zone);
    b.key(p, "weight", |item: &Item| item.weight);
    b.key(p, "tag", |item: &Item| item.tag);
    b.key(p, "urgent", |item: &Item| item.urgent);
    b.key(p, "score", |item: &Item| item.score());
    p
}

fn declare_params(b: &mut NetBuilder, params: &ParamState) {
    b.param("gate", params.gate);
    b.param("min_weight", params.min_weight);
    b.param("target_zone", params.target_zone.map(str::to_owned));
    b.param("threshold", params.threshold);
}

// ----- filter specifications -------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CmpOp {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OrderOp {
    Lt,
    Le,
    Gt,
    Ge,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum FilterSpec {
    None,
    ZoneEq(&'static str),
    ZoneNe(&'static str),
    ZoneOneOf(Vec<&'static str>),
    ZoneAbsent,
    ZonePresent,
    ZoneEqParam,
    ZoneNeParam,
    WeightCmp(CmpOp, i64),
    WeightCmpParam(CmpOp),
    TagAbsent,
    TagPresent,
    TagEq(i64),
    TagNe(i64),
    TagAtLeast(i64),
    UrgentEq(bool),
    UrgentNe(bool),
    ScoreOrderInt(OrderOp, i64),
    ScoreOrderHalf(OrderOp, i32),
    FnEvenWeight,
    FnHasZoneAndMinWeight(i64),
    AllOf(Box<FilterSpec>, Box<FilterSpec>),
}

impl FilterSpec {
    fn to_filter(&self, fn_name: &str) -> Option<Filter> {
        match self {
            FilterSpec::None => None,
            FilterSpec::ZoneEq(z) => Some(Filter::equal("zone", *z)),
            FilterSpec::ZoneNe(z) => Some(Filter::not_equal("zone", *z)),
            FilterSpec::ZoneOneOf(zs) => Some(Filter::one_of("zone", zs.iter().copied())),
            FilterSpec::ZoneAbsent => Some(Filter::absent("zone")),
            FilterSpec::ZonePresent => Some(Filter::present("zone")),
            FilterSpec::ZoneEqParam => Some(Filter::equal("zone", Parameter::named("target_zone"))),
            FilterSpec::ZoneNeParam => {
                Some(Filter::not_equal("zone", Parameter::named("target_zone")))
            }
            FilterSpec::WeightCmp(op, v) => Some(match op {
                CmpOp::Eq => Filter::equal("weight", *v),
                CmpOp::Ne => Filter::not_equal("weight", *v),
                CmpOp::Lt => Filter::less_than("weight", *v),
                CmpOp::Le => Filter::at_most("weight", *v),
                CmpOp::Gt => Filter::greater_than("weight", *v),
                CmpOp::Ge => Filter::at_least("weight", *v),
            }),
            FilterSpec::WeightCmpParam(op) => {
                let p = Parameter::named("min_weight");
                Some(match op {
                    CmpOp::Eq => Filter::equal("weight", p),
                    CmpOp::Ne => Filter::not_equal("weight", p),
                    CmpOp::Lt => Filter::less_than("weight", p),
                    CmpOp::Le => Filter::at_most("weight", p),
                    CmpOp::Gt => Filter::greater_than("weight", p),
                    CmpOp::Ge => Filter::at_least("weight", p),
                })
            }
            FilterSpec::TagAbsent => Some(Filter::absent("tag")),
            FilterSpec::TagPresent => Some(Filter::present("tag")),
            FilterSpec::TagEq(v) => Some(Filter::equal("tag", *v)),
            FilterSpec::TagNe(v) => Some(Filter::not_equal("tag", *v)),
            FilterSpec::TagAtLeast(v) => Some(Filter::at_least("tag", *v)),
            FilterSpec::UrgentEq(b) => Some(Filter::equal("urgent", *b)),
            FilterSpec::UrgentNe(b) => Some(Filter::not_equal("urgent", *b)),
            FilterSpec::ScoreOrderInt(op, v) => Some(match op {
                OrderOp::Lt => Filter::less_than("score", *v),
                OrderOp::Le => Filter::at_most("score", *v),
                OrderOp::Gt => Filter::greater_than("score", *v),
                OrderOp::Ge => Filter::at_least("score", *v),
            }),
            FilterSpec::ScoreOrderHalf(op, half) => {
                let v = f64::from(*half) * 0.5;
                Some(match op {
                    OrderOp::Lt => Filter::less_than("score", v),
                    OrderOp::Le => Filter::at_most("score", v),
                    OrderOp::Gt => Filter::greater_than("score", v),
                    OrderOp::Ge => Filter::at_least("score", v),
                })
            }
            FilterSpec::FnEvenWeight => Some(Filter::function(fn_name, |item: &Item| {
                item.weight % 2 == 0
            })),
            FilterSpec::FnHasZoneAndMinWeight(min_w) => {
                let min_w = *min_w;
                Some(Filter::function(fn_name, move |item: &Item| {
                    item.zone.is_some() && item.weight >= min_w
                }))
            }
            FilterSpec::AllOf(a, b) => {
                let fa = a.to_filter(&format!("{fn_name}_l"));
                let fb = b.to_filter(&format!("{fn_name}_r"));
                match (fa, fb) {
                    (Some(fa), Some(fb)) => Some(Filter::all_of([fa, fb])),
                    (Some(f), None) | (None, Some(f)) => Some(f),
                    (None, None) => None,
                }
            }
        }
    }

    fn accepts(&self, item: &Item, params: &ParamState) -> bool {
        match self {
            FilterSpec::None => true,
            FilterSpec::ZoneEq(z) => item.zone == Some(*z),
            FilterSpec::ZoneNe(z) => item.zone != Some(*z),
            FilterSpec::ZoneOneOf(zs) => item.zone.is_some_and(|z| zs.contains(&z)),
            FilterSpec::ZoneAbsent => item.zone.is_none(),
            FilterSpec::ZonePresent => item.zone.is_some(),
            FilterSpec::ZoneEqParam => match (item.zone, params.target_zone) {
                (Some(z), Some(p)) => z == p,
                _ => false,
            },
            FilterSpec::ZoneNeParam => match (item.zone, params.target_zone) {
                (Some(z), Some(p)) => z != p,
                _ => true,
            },
            FilterSpec::WeightCmp(op, v) => eval_cmp(*op, item.weight, *v),
            FilterSpec::WeightCmpParam(op) => eval_cmp(*op, item.weight, params.min_weight),
            FilterSpec::TagAbsent => item.tag.is_none(),
            FilterSpec::TagPresent => item.tag.is_some(),
            FilterSpec::TagEq(v) => item.tag == Some(*v),
            FilterSpec::TagNe(v) => item.tag != Some(*v),
            FilterSpec::TagAtLeast(v) => item.tag.is_some_and(|t| t >= *v),
            FilterSpec::UrgentEq(b) => item.urgent == *b,
            FilterSpec::UrgentNe(b) => item.urgent != *b,
            FilterSpec::ScoreOrderInt(op, v) => eval_order_f64(*op, item.score(), *v as f64),
            FilterSpec::ScoreOrderHalf(op, half) => {
                eval_order_f64(*op, item.score(), f64::from(*half) * 0.5)
            }
            FilterSpec::FnEvenWeight => item.weight % 2 == 0,
            FilterSpec::FnHasZoneAndMinWeight(min_w) => {
                item.zone.is_some() && item.weight >= *min_w
            }
            FilterSpec::AllOf(a, b) => a.accepts(item, params) && b.accepts(item, params),
        }
    }
}

fn eval_cmp(op: CmpOp, a: i64, b: i64) -> bool {
    match op {
        CmpOp::Eq => a == b,
        CmpOp::Ne => a != b,
        CmpOp::Lt => a < b,
        CmpOp::Le => a <= b,
        CmpOp::Gt => a > b,
        CmpOp::Ge => a >= b,
    }
}

fn eval_order_f64(op: OrderOp, a: f64, b: f64) -> bool {
    match op {
        OrderOp::Lt => a < b,
        OrderOp::Le => a <= b,
        OrderOp::Gt => a > b,
        OrderOp::Ge => a >= b,
    }
}

/// Filter for a `ResetArc` or `SurveyArc`: either a normal per-token filter or
/// a `filter_all` closure over the whole free queue.
#[derive(Debug, Clone, PartialEq, Eq)]
enum AllFilterSpec {
    PerToken(FilterSpec),
    /// Picks tokens at even positions in the free queue, returned in reversed
    /// order to check that `petritype` restores queue order.
    OverAllEvenPositionsReversed,
    /// Picks tokens with `weight * len >= sum_weight`, returned in reversed order.
    OverAllAtLeastMeanReversed,
}

impl AllFilterSpec {
    fn select_indices(&self, free_items: &[&Item], params: &ParamState) -> Vec<usize> {
        match self {
            AllFilterSpec::PerToken(spec) => free_items
                .iter()
                .enumerate()
                .filter(|(_, item)| spec.accepts(item, params))
                .map(|(idx, _)| idx)
                .collect(),
            AllFilterSpec::OverAllEvenPositionsReversed => {
                (0..free_items.len()).filter(|i| i % 2 == 0).collect()
            }
            AllFilterSpec::OverAllAtLeastMeanReversed => {
                let len = free_items.len() as i64;
                let sum: i64 = free_items.iter().map(|it| it.weight).sum();
                free_items
                    .iter()
                    .enumerate()
                    .filter(|(_, it)| it.weight * len >= sum)
                    .map(|(idx, _)| idx)
                    .collect()
            }
        }
    }

    fn apply_reset(&self, arc: ResetArc<Item>, fn_name: &str) -> ResetArc<Item> {
        match self {
            AllFilterSpec::PerToken(spec) => match spec.to_filter(fn_name) {
                Some(f) => arc.filter(f),
                None => arc,
            },
            AllFilterSpec::OverAllEvenPositionsReversed => {
                arc.filter_all(fn_name, |items: &[&Item]| {
                    items
                        .iter()
                        .enumerate()
                        .filter(|(i, _)| i % 2 == 0)
                        .map(|(_, it)| *it)
                        .rev()
                        .collect()
                })
            }
            AllFilterSpec::OverAllAtLeastMeanReversed => {
                arc.filter_all(fn_name, |items: &[&Item]| {
                    let len = items.len() as i64;
                    let sum: i64 = items.iter().map(|it| it.weight).sum();
                    items
                        .iter()
                        .copied()
                        .filter(|it| it.weight * len >= sum)
                        .rev()
                        .collect()
                })
            }
        }
    }

    fn apply_survey(&self, arc: SurveyArc<Item>, fn_name: &str) -> SurveyArc<Item> {
        match self {
            AllFilterSpec::PerToken(spec) => match spec.to_filter(fn_name) {
                Some(f) => arc.filter(f),
                None => arc,
            },
            AllFilterSpec::OverAllEvenPositionsReversed => {
                arc.filter_all(fn_name, |items: &[&Item]| {
                    items
                        .iter()
                        .enumerate()
                        .filter(|(i, _)| i % 2 == 0)
                        .map(|(_, it)| *it)
                        .rev()
                        .collect()
                })
            }
            AllFilterSpec::OverAllAtLeastMeanReversed => {
                arc.filter_all(fn_name, |items: &[&Item]| {
                    let len = items.len() as i64;
                    let sum: i64 = items.iter().map(|it| it.weight).sum();
                    items
                        .iter()
                        .copied()
                        .filter(|it| it.weight * len >= sum)
                        .rev()
                        .collect()
                })
            }
        }
    }
}

// ----- guard specifications --------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
struct SameKeySpec {
    first_arc: usize,
    first_key: KeyField,
    second_arc: usize,
    second_key: KeyField,
    /// When true, pass `(second, first)` to `Guard::same_key` to verify declaration
    /// order governs regardless of argument order.
    swap_order: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum GuardSpec {
    /// Parameter-only guard: `*gate`.
    ParamGate,
    /// Parameter-only guard: `*threshold >= min`.
    ParamThresholdAtLeast(i64),
    /// Single-arc guard: `sum(weights of arc) % modulus == rem`.
    SingleArcWeightMod { arc: usize, modulus: i64, rem: i64 },
    /// Partial-arc guard over two arcs (handed in reversed order `(b, a)`):
    /// `sum(a) + sum(b) >= min_sum`.
    PairSumAtLeast { a: usize, b: usize, min_sum: i64 },
    /// Partial-arc guard over two arcs: `first_weight(a) <= first_weight(b)` (true if either empty).
    PairFirstWeightLe { a: usize, b: usize },
    /// Whole-binding guard over all 3 arcs + `threshold` parameter (in non-declaration order):
    /// `total_weight <= *threshold`.
    Whole3SumAtMostThreshold,
    /// Whole-binding guard over all 3 arcs: `total_weight % modulus == rem`.
    Whole3SumMod { modulus: i64, rem: i64 },
    /// Whole-binding guard over 2 arcs + `threshold`: `total_weight <= *threshold`.
    Whole2SumAtMostThreshold,
}

/// How an arc hands tokens to a guard (`&Item` vs `&[&Item]`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GuardArgShape {
    One,
    Slice,
}

impl GuardSpec {
    fn to_guard(&self, name: &str, arc_names: &[&'static str], shapes: &[GuardArgShape]) -> Guard {
        match *self {
            GuardSpec::ParamGate => Guard::function(name, ("gate",), |gate: &bool| *gate),
            GuardSpec::ParamThresholdAtLeast(min) => {
                Guard::function(name, ("threshold",), move |t: &i64| *t >= min)
            }
            GuardSpec::SingleArcWeightMod { arc, modulus, rem } => match shapes[arc] {
                GuardArgShape::One => Guard::function(name, (arc_names[arc],), move |it: &Item| {
                    it.weight.rem_euclid(modulus) == rem
                }),
                GuardArgShape::Slice => {
                    Guard::function(name, (arc_names[arc],), move |its: &[&Item]| {
                        let s: i64 = its.iter().map(|it| it.weight).sum();
                        s.rem_euclid(modulus) == rem
                    })
                }
            },
            GuardSpec::PairSumAtLeast { a, b, min_sum } => match (shapes[b], shapes[a]) {
                (GuardArgShape::One, GuardArgShape::One) => Guard::function(
                    name,
                    (arc_names[b], arc_names[a]),
                    move |ib: &Item, ia: &Item| ia.weight + ib.weight >= min_sum,
                ),
                (GuardArgShape::One, GuardArgShape::Slice) => Guard::function(
                    name,
                    (arc_names[b], arc_names[a]),
                    move |ib: &Item, ia: &[&Item]| {
                        let sa: i64 = ia.iter().map(|it| it.weight).sum();
                        sa + ib.weight >= min_sum
                    },
                ),
                (GuardArgShape::Slice, GuardArgShape::One) => Guard::function(
                    name,
                    (arc_names[b], arc_names[a]),
                    move |ib: &[&Item], ia: &Item| {
                        let sb: i64 = ib.iter().map(|it| it.weight).sum();
                        ia.weight + sb >= min_sum
                    },
                ),
                (GuardArgShape::Slice, GuardArgShape::Slice) => Guard::function(
                    name,
                    (arc_names[b], arc_names[a]),
                    move |ib: &[&Item], ia: &[&Item]| {
                        let sa: i64 = ia.iter().map(|it| it.weight).sum();
                        let sb: i64 = ib.iter().map(|it| it.weight).sum();
                        sa + sb >= min_sum
                    },
                ),
            },
            GuardSpec::PairFirstWeightLe { a, b } => match (shapes[a], shapes[b]) {
                (GuardArgShape::One, GuardArgShape::One) => Guard::function(
                    name,
                    (arc_names[a], arc_names[b]),
                    |ia: &Item, ib: &Item| ia.weight <= ib.weight,
                ),
                (GuardArgShape::One, GuardArgShape::Slice) => Guard::function(
                    name,
                    (arc_names[a], arc_names[b]),
                    |ia: &Item, ib: &[&Item]| ib.first().is_none_or(|b0| ia.weight <= b0.weight),
                ),
                (GuardArgShape::Slice, GuardArgShape::One) => Guard::function(
                    name,
                    (arc_names[a], arc_names[b]),
                    |ia: &[&Item], ib: &Item| ia.first().is_none_or(|a0| a0.weight <= ib.weight),
                ),
                (GuardArgShape::Slice, GuardArgShape::Slice) => Guard::function(
                    name,
                    (arc_names[a], arc_names[b]),
                    |ia: &[&Item], ib: &[&Item]| match (ia.first(), ib.first()) {
                        (Some(a0), Some(b0)) => a0.weight <= b0.weight,
                        _ => true,
                    },
                ),
            },
            GuardSpec::Whole3SumAtMostThreshold => {
                // Handed in non-declaration order: (arc2, arc0, threshold, arc1).
                match (shapes[2], shapes[0], shapes[1]) {
                    (GuardArgShape::One, GuardArgShape::One, GuardArgShape::One) => {
                        Guard::function(
                            name,
                            (arc_names[2], arc_names[0], "threshold", arc_names[1]),
                            |i2: &Item, i0: &Item, t: &i64, i1: &Item| {
                                i0.weight + i1.weight + i2.weight <= *t
                            },
                        )
                    }
                    (GuardArgShape::One, GuardArgShape::Slice, GuardArgShape::Slice) => {
                        Guard::function(
                            name,
                            (arc_names[2], arc_names[0], "threshold", arc_names[1]),
                            |i2: &Item, i0: &[&Item], t: &i64, i1: &[&Item]| {
                                let s0: i64 = i0.iter().map(|it| it.weight).sum();
                                let s1: i64 = i1.iter().map(|it| it.weight).sum();
                                s0 + s1 + i2.weight <= *t
                            },
                        )
                    }
                    (GuardArgShape::Slice, GuardArgShape::One, GuardArgShape::Slice) => {
                        Guard::function(
                            name,
                            (arc_names[2], arc_names[0], "threshold", arc_names[1]),
                            |i2: &[&Item], i0: &Item, t: &i64, i1: &[&Item]| {
                                let s1: i64 = i1.iter().map(|it| it.weight).sum();
                                let s2: i64 = i2.iter().map(|it| it.weight).sum();
                                i0.weight + s1 + s2 <= *t
                            },
                        )
                    }
                    (GuardArgShape::Slice, GuardArgShape::Slice, GuardArgShape::One) => {
                        Guard::function(
                            name,
                            (arc_names[2], arc_names[0], "threshold", arc_names[1]),
                            |i2: &[&Item], i0: &[&Item], t: &i64, i1: &Item| {
                                let s0: i64 = i0.iter().map(|it| it.weight).sum();
                                let s2: i64 = i2.iter().map(|it| it.weight).sum();
                                s0 + i1.weight + s2 <= *t
                            },
                        )
                    }
                    (GuardArgShape::Slice, GuardArgShape::Slice, GuardArgShape::Slice) => {
                        Guard::function(
                            name,
                            (arc_names[2], arc_names[0], "threshold", arc_names[1]),
                            |i2: &[&Item], i0: &[&Item], t: &i64, i1: &[&Item]| {
                                let s0: i64 = i0.iter().map(|it| it.weight).sum();
                                let s1: i64 = i1.iter().map(|it| it.weight).sum();
                                let s2: i64 = i2.iter().map(|it| it.weight).sum();
                                s0 + s1 + s2 <= *t
                            },
                        )
                    }
                    (GuardArgShape::One, GuardArgShape::One, GuardArgShape::Slice) => {
                        Guard::function(
                            name,
                            (arc_names[2], arc_names[0], "threshold", arc_names[1]),
                            |i2: &Item, i0: &Item, t: &i64, i1: &[&Item]| {
                                let s1: i64 = i1.iter().map(|it| it.weight).sum();
                                i0.weight + s1 + i2.weight <= *t
                            },
                        )
                    }
                    (GuardArgShape::One, GuardArgShape::Slice, GuardArgShape::One) => {
                        Guard::function(
                            name,
                            (arc_names[2], arc_names[0], "threshold", arc_names[1]),
                            |i2: &Item, i0: &[&Item], t: &i64, i1: &Item| {
                                let s0: i64 = i0.iter().map(|it| it.weight).sum();
                                s0 + i1.weight + i2.weight <= *t
                            },
                        )
                    }
                    (GuardArgShape::Slice, GuardArgShape::One, GuardArgShape::One) => {
                        Guard::function(
                            name,
                            (arc_names[2], arc_names[0], "threshold", arc_names[1]),
                            |i2: &[&Item], i0: &Item, t: &i64, i1: &Item| {
                                let s2: i64 = i2.iter().map(|it| it.weight).sum();
                                i0.weight + i1.weight + s2 <= *t
                            },
                        )
                    }
                }
            }
            GuardSpec::Whole3SumMod { modulus, rem } => match (shapes[0], shapes[1], shapes[2]) {
                (GuardArgShape::One, GuardArgShape::One, GuardArgShape::One) => Guard::function(
                    name,
                    (arc_names[0], arc_names[1], arc_names[2]),
                    move |i0: &Item, i1: &Item, i2: &Item| {
                        (i0.weight + i1.weight + i2.weight).rem_euclid(modulus) == rem
                    },
                ),
                (GuardArgShape::Slice, GuardArgShape::Slice, GuardArgShape::Slice) => {
                    Guard::function(
                        name,
                        (arc_names[0], arc_names[1], arc_names[2]),
                        move |i0: &[&Item], i1: &[&Item], i2: &[&Item]| {
                            let s: i64 = i0
                                .iter()
                                .chain(i1.iter())
                                .chain(i2.iter())
                                .map(|it| it.weight)
                                .sum();
                            s.rem_euclid(modulus) == rem
                        },
                    )
                }
                (GuardArgShape::One, GuardArgShape::Slice, GuardArgShape::Slice) => {
                    Guard::function(
                        name,
                        (arc_names[0], arc_names[1], arc_names[2]),
                        move |i0: &Item, i1: &[&Item], i2: &[&Item]| {
                            let s: i64 = i0.weight
                                + i1.iter().chain(i2.iter()).map(|it| it.weight).sum::<i64>();
                            s.rem_euclid(modulus) == rem
                        },
                    )
                }
                (GuardArgShape::Slice, GuardArgShape::One, GuardArgShape::Slice) => {
                    Guard::function(
                        name,
                        (arc_names[0], arc_names[1], arc_names[2]),
                        move |i0: &[&Item], i1: &Item, i2: &[&Item]| {
                            let s: i64 = i1.weight
                                + i0.iter().chain(i2.iter()).map(|it| it.weight).sum::<i64>();
                            s.rem_euclid(modulus) == rem
                        },
                    )
                }
                (GuardArgShape::Slice, GuardArgShape::Slice, GuardArgShape::One) => {
                    Guard::function(
                        name,
                        (arc_names[0], arc_names[1], arc_names[2]),
                        move |i0: &[&Item], i1: &[&Item], i2: &Item| {
                            let s: i64 = i2.weight
                                + i0.iter().chain(i1.iter()).map(|it| it.weight).sum::<i64>();
                            s.rem_euclid(modulus) == rem
                        },
                    )
                }
                (GuardArgShape::One, GuardArgShape::One, GuardArgShape::Slice) => Guard::function(
                    name,
                    (arc_names[0], arc_names[1], arc_names[2]),
                    move |i0: &Item, i1: &Item, i2: &[&Item]| {
                        let s: i64 =
                            i0.weight + i1.weight + i2.iter().map(|it| it.weight).sum::<i64>();
                        s.rem_euclid(modulus) == rem
                    },
                ),
                (GuardArgShape::One, GuardArgShape::Slice, GuardArgShape::One) => Guard::function(
                    name,
                    (arc_names[0], arc_names[1], arc_names[2]),
                    move |i0: &Item, i1: &[&Item], i2: &Item| {
                        let s: i64 =
                            i0.weight + i2.weight + i1.iter().map(|it| it.weight).sum::<i64>();
                        s.rem_euclid(modulus) == rem
                    },
                ),
                (GuardArgShape::Slice, GuardArgShape::One, GuardArgShape::One) => Guard::function(
                    name,
                    (arc_names[0], arc_names[1], arc_names[2]),
                    move |i0: &[&Item], i1: &Item, i2: &Item| {
                        let s: i64 =
                            i1.weight + i2.weight + i0.iter().map(|it| it.weight).sum::<i64>();
                        s.rem_euclid(modulus) == rem
                    },
                ),
            },
            GuardSpec::Whole2SumAtMostThreshold => match (shapes[1], shapes[0]) {
                (GuardArgShape::One, GuardArgShape::One) => Guard::function(
                    name,
                    (arc_names[1], "threshold", arc_names[0]),
                    |i1: &Item, t: &i64, i0: &Item| i0.weight + i1.weight <= *t,
                ),
                (GuardArgShape::Slice, GuardArgShape::Slice) => Guard::function(
                    name,
                    (arc_names[1], "threshold", arc_names[0]),
                    |i1: &[&Item], t: &i64, i0: &[&Item]| {
                        let s0: i64 = i0.iter().map(|it| it.weight).sum();
                        let s1: i64 = i1.iter().map(|it| it.weight).sum();
                        s0 + s1 <= *t
                    },
                ),
                (GuardArgShape::One, GuardArgShape::Slice) => Guard::function(
                    name,
                    (arc_names[1], "threshold", arc_names[0]),
                    |i1: &Item, t: &i64, i0: &[&Item]| {
                        let s0: i64 = i0.iter().map(|it| it.weight).sum();
                        s0 + i1.weight <= *t
                    },
                ),
                (GuardArgShape::Slice, GuardArgShape::One) => Guard::function(
                    name,
                    (arc_names[1], "threshold", arc_names[0]),
                    |i1: &[&Item], t: &i64, i0: &Item| {
                        let s1: i64 = i1.iter().map(|it| it.weight).sum();
                        i0.weight + s1 <= *t
                    },
                ),
            },
        }
    }

    fn passes(&self, chosen_items: &[Vec<&Item>], params: &ParamState) -> bool {
        let sum_arc = |a: usize| -> i64 { chosen_items[a].iter().map(|it| it.weight).sum() };
        match *self {
            GuardSpec::ParamGate => params.gate,
            GuardSpec::ParamThresholdAtLeast(min) => params.threshold >= min,
            GuardSpec::SingleArcWeightMod { arc, modulus, rem } => {
                sum_arc(arc).rem_euclid(modulus) == rem
            }
            GuardSpec::PairSumAtLeast { a, b, min_sum } => sum_arc(a) + sum_arc(b) >= min_sum,
            GuardSpec::PairFirstWeightLe { a, b } => {
                match (chosen_items[a].first(), chosen_items[b].first()) {
                    (Some(a0), Some(b0)) => a0.weight <= b0.weight,
                    _ => true,
                }
            }
            GuardSpec::Whole3SumAtMostThreshold => {
                sum_arc(0) + sum_arc(1) + sum_arc(2) <= params.threshold
            }
            GuardSpec::Whole3SumMod { modulus, rem } => {
                (sum_arc(0) + sum_arc(1) + sum_arc(2)).rem_euclid(modulus) == rem
            }
            GuardSpec::Whole2SumAtMostThreshold => sum_arc(0) + sum_arc(1) <= params.threshold,
        }
    }
}

fn attach_guards(
    tb: &mut TransitionBuilder<'_>,
    same_keys: &[SameKeySpec],
    guards: &[GuardSpec],
    arc_names: &[&'static str],
    shapes: &[GuardArgShape],
    prefix: &str,
) {
    let mut parts: Vec<Guard> = Vec::new();
    for sk in same_keys {
        let first = (arc_names[sk.first_arc], Item::key_name(sk.first_key));
        let second = (arc_names[sk.second_arc], Item::key_name(sk.second_key));
        if sk.swap_order {
            parts.push(Guard::same_key(second, first));
        } else {
            parts.push(Guard::same_key(first, second));
        }
    }
    for (idx, g) in guards.iter().enumerate() {
        parts.push(g.to_guard(&format!("{prefix}_g{idx}"), arc_names, shapes));
    }
    match parts.len() {
        0 => {}
        1 => {
            tb.guard(parts.pop().unwrap());
        }
        _ => {
            tb.guard(Guard::all_of(parts));
        }
    }
}

// ----- brute-force reference oracle ------------------------------------------

#[derive(Debug, Clone)]
enum OracleArcKind {
    Take {
        count: usize,
        filter: FilterSpec,
    },
    Read {
        count: usize,
        filter: FilterSpec,
    },
    Reset {
        at_least: usize,
        filter: AllFilterSpec,
    },
    Survey {
        at_least: usize,
        filter: AllFilterSpec,
    },
    Inhibit {
        count: usize,
        filter: FilterSpec,
    },
}

impl OracleArcKind {
    fn consumes(&self) -> bool {
        matches!(
            self,
            OracleArcKind::Take { .. } | OracleArcKind::Reset { .. }
        )
    }

    fn inhibits(&self) -> bool {
        matches!(self, OracleArcKind::Inhibit { .. })
    }

    fn fixed_take_weight(&self) -> Option<u32> {
        match self {
            OracleArcKind::Take { count, .. } => Some(*count as u32),
            _ => None,
        }
    }

    fn is_read_like(&self) -> bool {
        matches!(
            self,
            OracleArcKind::Read { .. } | OracleArcKind::Survey { .. }
        )
    }
}

#[derive(Debug, Clone)]
struct OracleInputArc {
    place: usize,
    kind: OracleArcKind,
}

#[derive(Debug, Clone, Copy)]
enum OracleOutputMost {
    Fixed(u32),
    Took(usize),
}

#[derive(Debug, Clone)]
struct OracleOutputArc {
    place: usize,
    most: OracleOutputMost,
    /// The input arc whose tokens it passes on, all of them; `None` for an
    /// arc of new tokens.
    passes_on: Option<usize>,
    /// Whether the transition function gives it exactly its most, so that
    /// where the tokens arrive is known.
    exact: bool,
}

impl OracleOutputArc {
    /// An arc of new tokens whose transition function may give fewer than
    /// its most.
    fn new(place: usize, most: OracleOutputMost) -> OracleOutputArc {
        OracleOutputArc {
            place,
            most,
            passes_on: None,
            exact: false,
        }
    }
}

/// The sum of the mosts of the output arcs of `t` into `place`, `took`
/// giving how many an input arc took and `times` multiplying a fixed number.
fn oracle_mosts_into(
    t: &OracleTransition,
    place: usize,
    took: impl Fn(usize) -> u32,
    times: u32,
) -> u32 {
    t.outputs
        .iter()
        .filter(|out| out.place == place)
        .map(|out| match out.most {
            OracleOutputMost::Fixed(m) => m.saturating_mul(times),
            OracleOutputMost::Took(src) => took(src),
        })
        .sum()
}

/// The places the output arcs of `t` go into, each once, in the order of
/// their first arcs.
fn oracle_output_places(t: &OracleTransition) -> Vec<usize> {
    let mut places: Vec<usize> = Vec::new();
    for out in &t.outputs {
        if !places.contains(&out.place) {
            places.push(out.place);
        }
    }
    places
}

#[derive(Debug, Clone)]
struct OraclePlaceState {
    id: PlaceId,
    tokens: Vec<(TokenId, Item)>,
    minimum: u32,
    capacity: Option<u32>,
}

#[derive(Debug, Clone)]
struct OracleTransition {
    inputs: Vec<OracleInputArc>,
    outputs: Vec<OracleOutputArc>,
    same_keys: Vec<SameKeySpec>,
    guards: Vec<GuardSpec>,
    auto_concurrency: u32,
    batch: Option<(u32, Option<u32>)>,
    switched_on: bool,
    /// Whether a placement function gives the outputs, listing the output
    /// arcs' tokens in turn ([`in_turn`]); otherwise they land arc by arc,
    /// in the order the arcs are declared.
    placed: bool,
}

/// The tokens of two output arcs in turn, the first of each and then the
/// second of each, and so on: what the placement function of a transition
/// the oracle reckons as `placed` answers.
fn in_turn<A, B>(
    (first, firsts): (&OutputArcRef<Item>, Vec<A>),
    (second, seconds): (&OutputArcRef<Item>, Vec<B>),
) -> Placement
where
    A: Into<Out<Item>>,
    B: Into<Out<Item>>,
{
    let mut placement = Placement::new();
    let (mut firsts, mut seconds) = (firsts.into_iter(), seconds.into_iter());
    loop {
        let (a, b) = (firsts.next(), seconds.next());
        if a.is_none() && b.is_none() {
            return placement;
        }
        if let Some(a) = a {
            placement.push(first, a);
        }
        if let Some(b) = b {
            placement.push(second, b);
        }
    }
}

/// What each input arc chose: list of `(queue_pos, TokenId)` (empty for inhibitor).
type OracleTuple = Vec<Vec<(usize, TokenId)>>;

/// An arc of all's tokens given the whole choice so far, or `None`.
type RestOf<'a> = dyn Fn(usize, &OracleTuple) -> Option<Vec<(usize, TokenId)>> + 'a;

/// Generate all `k`-combinations of `items` in strict lexicographic order.
fn combinations(items: &[(usize, TokenId)], k: usize) -> Vec<Vec<(usize, TokenId)>> {
    if k == 0 {
        return vec![Vec::new()];
    }
    if items.len() < k {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut idxs: Vec<usize> = (0..k).collect();
    loop {
        out.push(idxs.iter().map(|&i| items[i]).collect());
        let Some(pos) = (0..k).rev().find(|&i| idxs[i] < items.len() - k + i) else {
            break;
        };
        idxs[pos] += 1;
        for j in pos + 1..k {
            idxs[j] = idxs[j - 1] + 1;
        }
    }
    out
}

/// Brute-force single-time search with `aside` (already-taken `(place, pos)` pairs),
/// `reserved` (room reserved per place), `in_use` (tokens an earlier firing reads,
/// which an arc that takes passes over and a reset arc waits for), and optional
/// `held_first` (first time's binding for batch times 2+).
///
/// The arcs of a number are enumerated in declaration order, each its tokens in
/// lexicographic order of arrival; for each whole choice of theirs, each arc of
/// all then has what is left on its place: a reset arc what no arc of a number
/// chose, and a survey arc what the reset arc left too (`arcs.md` 10).
#[allow(clippy::too_many_arguments)]
fn oracle_single_search(
    places: &[OraclePlaceState],
    params: &ParamState,
    t: &OracleTransition,
    aside: &[(usize, usize)],
    reserved: &[(usize, u32)],
    in_use: &[(usize, usize)],
    held_first: Option<&OracleTuple>,
) -> Option<OracleTuple> {
    if !t.switched_on {
        return None;
    }

    let aside_count = |p: usize| -> usize { aside.iter().filter(|&&(pl, _)| pl == p).count() };
    let is_aside = |p: usize, pos: usize| -> bool { aside.contains(&(p, pos)) };
    // A taken token is fixed by the arcs of a number on its place.
    let fixed_taken = |p: usize| -> u32 {
        t.inputs
            .iter()
            .filter(|arc| arc.place == p)
            .filter_map(|arc| arc.kind.fixed_take_weight())
            .sum()
    };

    // 1. Check minimum for every place with fixed-number taking arcs.
    for (p_idx, place) in places.iter().enumerate() {
        if place.minimum == 0 {
            continue;
        }
        let taking = fixed_taken(p_idx);
        if taking > 0 {
            let present = places[p_idx]
                .tokens
                .len()
                .saturating_sub(aside_count(p_idx)) as u32;
            if present < place.minimum.saturating_add(taking) {
                return None;
            }
        }
    }

    // 2. Check inhibitor arcs by linear scan (judged on first time alone in batch).
    if held_first.is_none() {
        for arc in &t.inputs {
            if let OracleArcKind::Inhibit { count, filter } = &arc.kind {
                let matching = places[arc.place]
                    .tokens
                    .iter()
                    .enumerate()
                    .filter(|&(pos, (_, item))| {
                        !is_aside(arc.place, pos) && filter.accepts(item, params)
                    })
                    .count();
                if matching >= *count {
                    return None;
                }
            }
        }
    }

    // A survey arc of a batch beside an arc that takes reads what each time
    // leaves; any other read-like arc of a later time is held to the first's.
    let beside_take = |arc_idx: usize| {
        t.inputs
            .iter()
            .any(|other| other.place == t.inputs[arc_idx].place && other.kind.consumes())
    };

    // 3. Raw candidate lists for every arc of a number, in declaration order,
    //    with NO same_key pruning, NO shared-place exclusion, and NO guard pruning.
    //    An arc of all has one placeholder, filled in once the rest chose.
    let mut per_arc_candidates: Vec<Vec<Vec<(usize, TokenId)>>> =
        Vec::with_capacity(t.inputs.len());
    for (arc_idx, arc) in t.inputs.iter().enumerate() {
        let p = arc.place;
        let matching = |filter: &FilterSpec, passes_in_use: bool| -> Vec<(usize, TokenId)> {
            places[p]
                .tokens
                .iter()
                .enumerate()
                .filter(|&(pos, (_, item))| {
                    !is_aside(p, pos)
                        && !(passes_in_use && in_use.contains(&(p, pos)))
                        && filter.accepts(item, params)
                })
                .map(|(pos, (id, _))| (pos, *id))
                .collect()
        };
        let candidates = match &arc.kind {
            OracleArcKind::Inhibit { .. }
            | OracleArcKind::Reset { .. }
            | OracleArcKind::Survey { .. } => vec![Vec::new()],
            OracleArcKind::Take { count, filter } => combinations(&matching(filter, true), *count),
            OracleArcKind::Read { count, filter } => match held_first {
                // Later times of a batch firing are held to the first time's read tokens.
                Some(first) => vec![first[arc_idx].clone()],
                None => combinations(&matching(filter, false), *count),
            },
        };
        if candidates.is_empty() {
            return None;
        }
        per_arc_candidates.push(candidates);
    }

    // An arc of all's tokens, given what the other arcs on its place chose:
    // `None` where it waits or has fewer than its least.
    let rest_of = |arc_idx: usize, current: &OracleTuple| -> Option<Vec<(usize, TokenId)>> {
        let arc = &t.inputs[arc_idx];
        let p = arc.place;
        let chosen_here = |pos: usize| {
            t.inputs.iter().enumerate().any(|(i, other)| {
                i != arc_idx && other.place == p && current[i].iter().any(|&(at, _)| at == pos)
            })
        };
        let rest: Vec<usize> = (0..places[p].tokens.len())
            .filter(|&pos| !is_aside(p, pos) && !chosen_here(pos))
            .collect();
        let items: Vec<&Item> = rest.iter().map(|&pos| &places[p].tokens[pos].1).collect();
        let (at_least, filter, takes) = match &arc.kind {
            OracleArcKind::Reset { at_least, filter } => (*at_least, filter, true),
            OracleArcKind::Survey { at_least, filter } => (*at_least, filter, false),
            _ => unreachable!("an arc of all"),
        };
        let pick = |indices: Vec<usize>| -> Vec<(usize, TokenId)> {
            indices
                .into_iter()
                .map(|idx| (rest[idx], places[p].tokens[rest[idx]].0))
                .collect()
        };
        if !takes {
            if let (Some(first), false) = (held_first, beside_take(arc_idx)) {
                return Some(first[arc_idx].clone());
            }
            let chosen = pick(filter.select_indices(&items, params));
            return (chosen.len() >= at_least).then_some(chosen);
        }
        // The most a place's limit lets it take: its place's minimum after
        // the arcs of a number take there, and the room in a place an output
        // arc that follows it feeds.
        let mut limit: Option<usize> = None;
        if places[p].minimum > 0 {
            let present = places[p].tokens.len().saturating_sub(aside_count(p)) as u32;
            let max_leave = present
                .saturating_sub(places[p].minimum)
                .saturating_sub(fixed_taken(p)) as usize;
            limit = Some(max_leave);
        }
        // Where other output arcs go into that place too, the room they
        // leave, their mosts counted, an arc of all at its least, shared
        // among the arcs that follow this one there.
        for q in oracle_output_places(t) {
            let follows = |out: &&OracleOutputArc| matches!(out.most, OracleOutputMost::Took(src) if src == arc_idx);
            let along = t
                .outputs
                .iter()
                .filter(|out| out.place == q)
                .filter(follows)
                .count() as u32;
            if along == 0 || q == p {
                continue;
            }
            let Some(cap) = places[q].capacity else {
                continue;
            };
            let beside: u32 = t
                .outputs
                .iter()
                .filter(|out| out.place == q && !follows(out))
                .map(|out| match out.most {
                    OracleOutputMost::Fixed(m) => m,
                    OracleOutputMost::Took(src) => match &t.inputs[src].kind {
                        OracleArcKind::Take { count, .. } => *count as u32,
                        OracleArcKind::Reset { at_least, .. } => *at_least as u32,
                        _ => unreachable!("an output arc follows an arc that takes"),
                    },
                })
                .sum();
            let held = places[q].tokens.len() as u32;
            let res: u32 = reserved
                .iter()
                .filter(|&&(pl, _)| pl == q)
                .map(|&(_, r)| r)
                .sum();
            let room = cap.saturating_sub(held).saturating_sub(res);
            let max_fit =
                (room.saturating_add(fixed_taken(q)).saturating_sub(beside) / along) as usize;
            limit = Some(limit.map_or(max_fit, |l| l.min(max_fit)));
        }
        let used = |pos: &usize| in_use.contains(&(p, *pos));
        let mut chosen = pick(filter.select_indices(&items, params));
        if let Some(lim) = limit {
            // A filter over all is handed no token in use, so it waits while
            // any token the other arcs leave is in use.
            if !matches!(filter, AllFilterSpec::PerToken(_)) && rest.iter().any(used) {
                return None;
            }
            // The oldest it may take, in use or not: it waits for one in use.
            chosen.truncate(lim);
            if chosen.iter().any(|(pos, _)| used(pos)) {
                return None;
            }
        } else {
            // It waits for any token in use that it would take; a filter over
            // all cannot be asked of one, so any in use.
            let waits = match filter {
                AllFilterSpec::PerToken(spec) => rest
                    .iter()
                    .any(|pos| used(pos) && spec.accepts(&places[p].tokens[*pos].1, params)),
                _ => rest.iter().any(used),
            };
            if waits {
                return None;
            }
        }
        (chosen.len() >= at_least).then_some(chosen)
    };

    // 4. Enumerate the full Cartesian product of the arcs of a number in strict
    //    declaration order; for each, the arcs of all (a reset arc before a
    //    survey arc), then pick the FIRST complete tuple satisfying
    //    distinctness, same_key, guards, and output capacity limits.
    let mut current: OracleTuple = vec![Vec::new(); t.inputs.len()];
    #[allow(clippy::too_many_arguments)]
    fn brute_force(
        arc_idx: usize,
        per_arc: &[Vec<Vec<(usize, TokenId)>>],
        places: &[OraclePlaceState],
        params: &ParamState,
        t: &OracleTransition,
        reserved: &[(usize, u32)],
        rest_of: &RestOf<'_>,
        current: &mut OracleTuple,
    ) -> bool {
        if arc_idx == per_arc.len() {
            for (i, arc) in t.inputs.iter().enumerate() {
                if matches!(
                    arc.kind,
                    OracleArcKind::Reset { .. } | OracleArcKind::Survey { .. }
                ) {
                    current[i].clear();
                }
            }
            for all in [true, false] {
                for (i, arc) in t.inputs.iter().enumerate() {
                    let fits = match arc.kind {
                        OracleArcKind::Reset { .. } => all,
                        OracleArcKind::Survey { .. } => !all,
                        _ => continue,
                    };
                    if !fits {
                        continue;
                    }
                    let Some(rest) = rest_of(i, current) else {
                        return false;
                    };
                    current[i] = rest;
                }
            }

            // (a) Shared-place distinctness: no token position chosen by two arcs on the same place.
            for i in 0..t.inputs.len() {
                if t.inputs[i].kind.inhibits() {
                    continue;
                }
                for j in (i + 1)..t.inputs.len() {
                    if t.inputs[j].kind.inhibits() || t.inputs[i].place != t.inputs[j].place {
                        continue;
                    }
                    if current[i]
                        .iter()
                        .any(|&(pi, _)| current[j].iter().any(|&(pj, _)| pi == pj))
                    {
                        return false;
                    }
                }
            }

            // (b) same_key checks.
            for sk in &t.same_keys {
                let Some(&(p1, _)) = current[sk.first_arc].first() else {
                    return false;
                };
                let Some(&(p2, _)) = current[sk.second_arc].first() else {
                    return false;
                };
                let v1 = places[t.inputs[sk.first_arc].place].tokens[p1]
                    .1
                    .key_value(sk.first_key);
                let v2 = places[t.inputs[sk.second_arc].place].tokens[p2]
                    .1
                    .key_value(sk.second_key);
                if v1.is_none() || v1 != v2 {
                    return false;
                }
            }

            // (c) All designer guards evaluated on the complete tuple.
            let chosen_items: Vec<Vec<&Item>> = t
                .inputs
                .iter()
                .enumerate()
                .map(|(i, arc)| {
                    current[i]
                        .iter()
                        .map(|&(pos, _)| &places[arc.place].tokens[pos].1)
                        .collect()
                })
                .collect();
            if !t.guards.iter().all(|g| g.passes(&chosen_items, params)) {
                return false;
            }

            // (d) Output place capacity checks: room for the sum of the
            // mosts into each place.
            for q in oracle_output_places(t) {
                let Some(cap) = places[q].capacity else {
                    continue;
                };
                let held = places[q].tokens.len() as u32;
                let res: u32 = reserved
                    .iter()
                    .filter(|&&(pl, _)| pl == q)
                    .map(|&(_, r)| r)
                    .sum();
                let room = cap.saturating_sub(held).saturating_sub(res);
                let most = oracle_mosts_into(t, q, |src| current[src].len() as u32, 1);
                let taken: u32 = t
                    .inputs
                    .iter()
                    .enumerate()
                    .filter(|(_, arc)| arc.place == q && arc.kind.consumes())
                    .map(|(i, _)| current[i].len() as u32)
                    .sum();
                let needs = most.saturating_sub(taken);
                if needs > room {
                    return false;
                }
            }

            return true;
        }

        for cand in &per_arc[arc_idx] {
            current[arc_idx] = cand.clone();
            if brute_force(
                arc_idx + 1,
                per_arc,
                places,
                params,
                t,
                reserved,
                rest_of,
                current,
            ) {
                return true;
            }
        }
        false
    }

    if brute_force(
        0,
        &per_arc_candidates,
        places,
        params,
        t,
        reserved,
        &rest_of,
        &mut current,
    ) {
        Some(current)
    } else {
        None
    }
}

/// Compute room reserved by a binding (with `times` = 1 for non-batch or batch times).
fn oracle_room_reserved(
    places: &[OraclePlaceState],
    t: &OracleTransition,
    tuple: &OracleTuple,
    times: u32,
) -> Vec<(usize, u32)> {
    let mut out_res = Vec::new();
    for q in oracle_output_places(t) {
        if places[q].capacity.is_none() {
            continue;
        }
        let most = oracle_mosts_into(t, q, |src| tuple[src].len() as u32, times);
        let taken: u32 = t
            .inputs
            .iter()
            .enumerate()
            .filter(|(_, arc)| arc.place == q && arc.kind.consumes())
            .map(|(i, _)| tuple[i].len() as u32)
            .sum();
        let needs = most.saturating_sub(taken);
        if needs > 0 {
            out_res.push((q, needs));
        }
    }
    out_res
}

/// Brute-force full binding (single or batch), returning `(tuple, batch_times)`.
fn oracle_binding(
    places: &[OraclePlaceState],
    params: &ParamState,
    t: &OracleTransition,
    aside: &[(usize, usize)],
    reserved: &[(usize, u32)],
) -> Option<(OracleTuple, Option<u32>)> {
    oracle_binding_in_use(places, params, t, aside, reserved, &[])
}

/// [`oracle_binding`] with the tokens at `in_use` read by earlier firings.
fn oracle_binding_in_use(
    places: &[OraclePlaceState],
    params: &ParamState,
    t: &OracleTransition,
    aside: &[(usize, usize)],
    reserved: &[(usize, u32)],
    in_use: &[(usize, usize)],
) -> Option<(OracleTuple, Option<u32>)> {
    let Some((at_least, at_most)) = t.batch else {
        return oracle_single_search(places, params, t, aside, reserved, in_use, None)
            .map(|tuple| (tuple, None));
    };

    let first = oracle_single_search(places, params, t, aside, reserved, in_use, None)?;
    let mut acc_aside = aside.to_vec();
    let mut acc_reserved = reserved.to_vec();
    let mut merged = first.clone();
    let mut last = first.clone();
    let mut times: u32 = 1;
    let max_times = at_most.unwrap_or(u32::MAX);

    while times < max_times {
        for (i, arc) in t.inputs.iter().enumerate() {
            if arc.kind.consumes() {
                acc_aside.extend(last[i].iter().map(|&(pos, _)| (arc.place, pos)));
            }
        }
        acc_reserved.extend(oracle_room_reserved(places, t, &last, 1));
        let Some(next) = oracle_single_search(
            places,
            params,
            t,
            &acc_aside,
            &acc_reserved,
            in_use,
            Some(&first),
        ) else {
            break;
        };
        for (i, arc) in t.inputs.iter().enumerate() {
            if arc.kind.consumes() {
                merged[i].extend_from_slice(&next[i]);
            }
        }
        last = next;
        times += 1;
    }
    // A survey arc beside an arc that takes reads what the last time left.
    for (i, arc) in t.inputs.iter().enumerate() {
        if matches!(arc.kind, OracleArcKind::Survey { .. })
            && t.inputs
                .iter()
                .any(|other| other.place == arc.place && other.kind.consumes())
        {
            merged[i] = last[i].clone();
        }
    }

    if times >= at_least {
        Some((merged, Some(times)))
    } else {
        None
    }
}

/// Brute-force enabling degree matching `rules/enabling.md` 7: each binding
/// found sets aside what it takes and the room it reserves, and puts what it
/// reads in use to an arc that takes.
fn oracle_degree(places: &[OraclePlaceState], params: &ParamState, t: &OracleTransition) -> u32 {
    if !t.switched_on {
        return 0;
    }
    let mut aside: Vec<(usize, usize)> = Vec::new();
    let mut reserved: Vec<(usize, u32)> = Vec::new();
    let mut in_use: Vec<(usize, usize)> = Vec::new();
    let mut degree: u32 = 0;
    while degree < t.auto_concurrency {
        let Some((tuple, batch_times)) =
            oracle_binding_in_use(places, params, t, &aside, &reserved, &in_use)
        else {
            break;
        };
        degree += 1;
        if degree == t.auto_concurrency {
            break;
        }
        let before = (aside.len(), reserved.len());
        for (i, arc) in t.inputs.iter().enumerate() {
            let positions = tuple[i].iter().map(|&(pos, _)| (arc.place, pos));
            if arc.kind.consumes() {
                aside.extend(positions);
            } else {
                in_use.extend(positions);
            }
        }
        reserved.extend(oracle_room_reserved(
            places,
            t,
            &tuple,
            batch_times.unwrap_or(1),
        ));
        if (aside.len(), reserved.len()) == before {
            return t.auto_concurrency;
        }
    }
    degree
}

fn oracle_expected_event_tokens(
    places: &[OraclePlaceState],
    t: &OracleTransition,
    tuple: &OracleTuple,
) -> Vec<InputToken> {
    let mut tokens = Vec::new();
    for (arc_idx, arc) in t.inputs.iter().enumerate() {
        if arc.kind.inhibits() {
            continue;
        }
        let does = if arc.kind.is_read_like() {
            Does::Read
        } else {
            Does::Take
        };
        let place_id = places[arc.place].id;
        for &(_, id) in &tuple[arc_idx] {
            tokens.push(InputToken {
                arc: arc_idx,
                place: place_id,
                id,
                does,
            });
        }
    }
    tokens
}

// ----- verification helper ---------------------------------------------------

fn snapshot_places(
    net: &Net,
    place_refs: &[PlaceRef<Item>],
    limits: &[(u32, Option<u32>)],
) -> Vec<OraclePlaceState> {
    place_refs
        .iter()
        .zip(limits)
        .map(|(&p, &(minimum, capacity))| {
            let tokens = net
                .tokens(p.id())
                .map(|(id, val)| (id, val.downcast_ref::<Item>().unwrap().clone()))
                .collect();
            OraclePlaceState {
                id: p.id(),
                tokens,
                minimum,
                capacity,
            }
        })
        .collect()
}

/// Checks a status's `enabled` and `enabling_degree`, and `why_held_back`,
/// against the brute-force oracle, and when `fire_and_verify` is true, fires
/// the transition and verifies the exact `Event::Launched` binding, `times`,
/// and remaining tokens.
fn check_against_oracle(
    net: &mut Net,
    t_id: TransitionId,
    place_refs: &[PlaceRef<Item>],
    limits: &[(u32, Option<u32>)],
    params: &ParamState,
    oracle_t: &OracleTransition,
    fire_and_verify: bool,
) -> Result<(), TestCaseError> {
    let places_before = snapshot_places(net, place_refs, limits);
    let expected_binding = oracle_binding(&places_before, params, oracle_t, &[], &[]);
    let expected_enabled = expected_binding.is_some();
    let expected_degree = oracle_degree(&places_before, params, oracle_t);

    let status = net.transition_status(t_id).unwrap();
    prop_assert_eq!(
        status.enabled,
        expected_enabled,
        "enabled mismatch; places={:?}, params={:?}",
        places_before,
        params
    );
    prop_assert_eq!(
        net.why_held_back(t_id).is_none(),
        expected_enabled,
        "why_held_back should be None iff enabled"
    );
    prop_assert_eq!(
        status.enabling_degree,
        expected_degree,
        "enabling_degree mismatch; places={:?}, params={:?}",
        places_before,
        params
    );

    if !fire_and_verify {
        return Ok(());
    }

    let Some((expected_tuple, expected_times)) = expected_binding else {
        let refused = net.fire_with(t_id, Launch::WAIT);
        prop_assert!(
            matches!(refused, Err(NetError::NotEnabled { .. })),
            "disabled transition should fail with NotEnabled, got {:?}",
            refused
        );
        return Ok(());
    };

    let expected_tokens = oracle_expected_event_tokens(&places_before, oracle_t, &expected_tuple);

    // Record remaining IDs expected in places that have NO output arcs from this transition.
    let output_places: Vec<usize> = oracle_t.outputs.iter().map(|o| o.place).collect();
    let mut expected_remaining: Vec<Vec<TokenId>> = places_before
        .iter()
        .map(|p| p.tokens.iter().map(|&(id, _)| id).collect())
        .collect();
    // A token passed back to the place it was taken from stays where it
    // stood.
    let passed_back = |arc_idx: usize| {
        oracle_t.outputs.iter().any(|out| {
            out.passes_on == Some(arc_idx) && out.place == oracle_t.inputs[arc_idx].place
        })
    };
    for (arc_idx, arc) in oracle_t.inputs.iter().enumerate() {
        if arc.kind.consumes() && !passed_back(arc_idx) {
            for &(_, taken_id) in &expected_tuple[arc_idx] {
                expected_remaining[arc.place].retain(|&id| id != taken_id);
            }
        }
    }
    // What arrives in each place along its output arcs: the tokens passed
    // on from another place, and `None` for each new one. Arc by arc, in the
    // order they are declared, or, where a placement function lists them in
    // turn, the first of each arc, then the second of each, and so on; a
    // token passed back to its own place arrives nowhere, in either. Known
    // only where every arc into the place gives exactly its most.
    let arrivals = |p_idx: usize| -> Option<Vec<Option<TokenId>>> {
        let mut by_arc: Vec<Vec<Option<TokenId>>> = Vec::new();
        for out in oracle_t.outputs.iter().filter(|out| out.place == p_idx) {
            if !out.exact {
                return None;
            }
            by_arc.push(match out.passes_on {
                Some(src) if oracle_t.inputs[src].place == p_idx => Vec::new(),
                Some(src) => expected_tuple[src]
                    .iter()
                    .map(|&(_, id)| Some(id))
                    .collect(),
                None => {
                    let n = match out.most {
                        OracleOutputMost::Fixed(m) => m.saturating_mul(expected_times.unwrap_or(1)),
                        OracleOutputMost::Took(src) => expected_tuple[src].len() as u32,
                    };
                    (0..n).map(|_| None).collect()
                }
            });
        }
        if !oracle_t.placed {
            return Some(by_arc.concat());
        }
        let rounds = by_arc.iter().map(Vec::len).max().unwrap_or(0);
        Some(
            (0..rounds)
                .flat_map(|round| by_arc.iter().filter_map(move |arc| arc.get(round).copied()))
                .collect(),
        )
    };
    let before_ids: Vec<TokenId> = places_before
        .iter()
        .flat_map(|p| p.tokens.iter().map(|&(id, _)| id))
        .collect();

    net.drain_events().for_each(drop);
    let firing = net
        .fire_with(t_id, Launch::WAIT)
        .expect("enabled transition fires")
        .expect("named fire returns a firing");
    prop_assert!(
        firing.outcome().is_some_and(|o| o.landed()),
        "inline firing should land, got {:?}",
        firing.outcome()
    );

    let events: Vec<Event> = net.drain_events().collect();
    let launched = events.iter().find_map(|ev| match ev {
        Event::Launched {
            tokens: Some(tokens),
            times,
            ..
        } => Some((tokens.clone(), *times)),
        _ => None,
    });
    let (actual_tokens, actual_times) = launched.expect("Launched event present");
    prop_assert_eq!(
        actual_tokens,
        expected_tokens,
        "chosen binding mismatch; places={:?}, params={:?}",
        places_before,
        params
    );
    prop_assert_eq!(
        actual_times,
        expected_times.map(u64::from),
        "batch times mismatch; places={:?}, params={:?}",
        places_before,
        params
    );

    // Verify exact tokens consumed from every non-output place (and read tokens stayed).
    for (p_idx, &p_ref) in place_refs.iter().enumerate() {
        let actual_ids: Vec<TokenId> = net.tokens(p_ref.id()).map(|(id, _)| id).collect();
        if !output_places.contains(&p_idx) {
            prop_assert_eq!(
                actual_ids,
                expected_remaining[p_idx].clone(),
                "post-fire tokens mismatch on place {}",
                p_idx
            );
        } else if let Some(arriving) = arrivals(p_idx) {
            let (kept, landed) =
                actual_ids.split_at(actual_ids.len().min(expected_remaining[p_idx].len()));
            prop_assert_eq!(
                kept,
                &expected_remaining[p_idx][..],
                "the tokens kept on output place {}",
                p_idx
            );
            prop_assert_eq!(
                landed.len(),
                arriving.len(),
                "the tokens landed on output place {}",
                p_idx
            );
            for (&id, expected) in landed.iter().zip(&arriving) {
                match expected {
                    Some(passed) => {
                        prop_assert_eq!(id, *passed, "a token passed on into place {}", p_idx)
                    }
                    None => prop_assert!(
                        !before_ids.contains(&id),
                        "a new token into place {}",
                        p_idx
                    ),
                }
            }
        } else {
            // Even when outputs land in this place, every previously present token that was NOT
            // consumed must still be at the front in its original order.
            prop_assert!(
                actual_ids.starts_with(&expected_remaining[p_idx]),
                "unconsumed tokens on output place {} should stay at front: actual={:?}, expected_prefix={:?}",
                p_idx,
                actual_ids,
                expected_remaining[p_idx]
            );
        }
    }

    // Re-check enabledness and degree immediately after firing.
    let places_after = snapshot_places(net, place_refs, limits);
    let expected_after_enabled =
        oracle_binding(&places_after, params, oracle_t, &[], &[]).is_some();
    let expected_after_degree = oracle_degree(&places_after, params, oracle_t);
    let status = net.transition_status(t_id).unwrap();
    prop_assert_eq!(status.enabled, expected_after_enabled);
    prop_assert_eq!(status.enabling_degree, expected_after_degree);

    Ok(())
}

// ----- proptest strategies ---------------------------------------------------

/// A zone for a net parameter that a filter reads, which holds one: `None` is
/// refused there (`rules/arcs.md` 14).
fn arb_zone_param() -> impl Strategy<Value = Option<&'static str>> {
    arb_zone_opt().prop_map(|zone| zone.or(Some("nowhere")))
}

fn arb_zone_opt() -> impl Strategy<Value = Option<&'static str>> {
    prop_oneof![
        1 => Just(None),
        2 => Just(Some("a")),
        2 => Just(Some("b")),
        2 => Just(Some("c")),
    ]
}

fn arb_item() -> impl Strategy<Value = Item> {
    (
        arb_zone_opt(),
        0i64..6,
        prop_oneof![1 => Just(None), 3 => (0i64..4).prop_map(Some)],
        any::<bool>(),
        0i32..10,
    )
        .prop_map(|(zone, weight, tag, urgent, score_half)| Item {
            zone,
            weight,
            tag,
            urgent,
            score_half,
        })
}

fn arb_params() -> impl Strategy<Value = ParamState> {
    (
        prop_oneof![3 => Just(true), 1 => Just(false)],
        0i64..6,
        arb_zone_param(),
        2i64..15,
    )
        .prop_map(|(gate, min_weight, target_zone, threshold)| ParamState {
            gate,
            min_weight,
            target_zone,
            threshold,
        })
}

fn arb_cmp_op() -> impl Strategy<Value = CmpOp> {
    prop_oneof![
        Just(CmpOp::Eq),
        Just(CmpOp::Ne),
        Just(CmpOp::Lt),
        Just(CmpOp::Le),
        Just(CmpOp::Gt),
        Just(CmpOp::Ge),
    ]
}

fn arb_order_op() -> impl Strategy<Value = OrderOp> {
    prop_oneof![
        Just(OrderOp::Lt),
        Just(OrderOp::Le),
        Just(OrderOp::Gt),
        Just(OrderOp::Ge),
    ]
}

fn arb_leaf_filter() -> impl Strategy<Value = FilterSpec> {
    prop_oneof![
        6 => Just(FilterSpec::None),
        2 => prop::sample::select(&ZONES).prop_map(FilterSpec::ZoneEq),
        1 => prop::sample::select(&ZONES).prop_map(FilterSpec::ZoneNe),
        2 => prop::collection::vec(prop::sample::select(&ZONES), 1..=2)
            .prop_map(FilterSpec::ZoneOneOf),
        1 => Just(FilterSpec::ZoneAbsent),
        1 => Just(FilterSpec::ZonePresent),
        2 => Just(FilterSpec::ZoneEqParam),
        1 => Just(FilterSpec::ZoneNeParam),
        2 => (arb_cmp_op(), 0i64..6).prop_map(|(op, v)| FilterSpec::WeightCmp(op, v)),
        2 => arb_cmp_op().prop_map(FilterSpec::WeightCmpParam),
        1 => Just(FilterSpec::TagAbsent),
        1 => Just(FilterSpec::TagPresent),
        1 => (0i64..4).prop_map(FilterSpec::TagEq),
        1 => (0i64..4).prop_map(FilterSpec::TagNe),
        1 => (0i64..4).prop_map(FilterSpec::TagAtLeast),
        1 => any::<bool>().prop_map(FilterSpec::UrgentEq),
        1 => any::<bool>().prop_map(FilterSpec::UrgentNe),
        1 => (arb_order_op(), 0i64..5).prop_map(|(op, v)| FilterSpec::ScoreOrderInt(op, v)),
        1 => (arb_order_op(), 0i32..10).prop_map(|(op, h)| FilterSpec::ScoreOrderHalf(op, h)),
        2 => Just(FilterSpec::FnEvenWeight),
        2 => (0i64..4).prop_map(FilterSpec::FnHasZoneAndMinWeight),
    ]
}

fn arb_filter() -> impl Strategy<Value = FilterSpec> {
    prop_oneof![
        4 => arb_leaf_filter(),
        1 => (arb_leaf_filter(), arb_leaf_filter())
            .prop_map(|(a, b)| FilterSpec::AllOf(Box::new(a), Box::new(b))),
    ]
}

fn arb_all_filter() -> impl Strategy<Value = AllFilterSpec> {
    prop_oneof![
        4 => arb_filter().prop_map(AllFilterSpec::PerToken),
        2 => Just(AllFilterSpec::OverAllEvenPositionsReversed),
        2 => Just(AllFilterSpec::OverAllAtLeastMeanReversed),
    ]
}

fn arb_key_field() -> impl Strategy<Value = KeyField> {
    prop_oneof![
        3 => Just(KeyField::Zone),
        2 => Just(KeyField::Weight),
        2 => Just(KeyField::Tag),
        1 => Just(KeyField::Urgent),
    ]
}

// ----- Property 1: multi-arc take/read, shared places, same_key, filters, guards ---

#[derive(Debug, Clone)]
enum SameKeyPattern {
    None,
    Pair01(KeyField, bool),
    Pair02(KeyField, bool),
    Pair12(KeyField, bool),
    /// Star: arc 0 paired with both arc 1 and arc 2.
    Star0(KeyField, KeyField, bool),
    /// Multi-key: arc 0 and arc 1 paired on two different keys (`zone` and `urgent`).
    Double01(bool),
}

fn arb_same_key_pattern() -> impl Strategy<Value = SameKeyPattern> {
    prop_oneof![
        2 => Just(SameKeyPattern::None),
        2 => (arb_key_field(), any::<bool>()).prop_map(|(k, s)| SameKeyPattern::Pair01(k, s)),
        2 => (arb_key_field(), any::<bool>()).prop_map(|(k, s)| SameKeyPattern::Pair02(k, s)),
        2 => (arb_key_field(), any::<bool>()).prop_map(|(k, s)| SameKeyPattern::Pair12(k, s)),
        2 => (arb_key_field(), arb_key_field(), any::<bool>())
            .prop_map(|(k1, k2, s)| SameKeyPattern::Star0(k1, k2, s)),
        2 => any::<bool>().prop_map(SameKeyPattern::Double01),
    ]
}

#[derive(Debug, Clone)]
enum GuardCombo3 {
    None,
    ParamOnly,
    ParamThreshold(i64),
    SingleArc(usize, i64, i64),
    PartialPair(usize, usize, i64),
    PartialPairOrder(usize, usize),
    WholeThreshold,
    WholeMod(i64, i64),
    ParamAndPartial(usize, usize, i64),
    SingleAndWhole(usize, i64),
}

fn arb_guard_combo3() -> impl Strategy<Value = GuardCombo3> {
    prop_oneof![
        2 => Just(GuardCombo3::None),
        1 => Just(GuardCombo3::ParamOnly),
        1 => (4i64..12).prop_map(GuardCombo3::ParamThreshold),
        2 => (0usize..3, 2i64..4, 0i64..2)
            .prop_map(|(a, m, r)| GuardCombo3::SingleArc(a, m, r % m)),
        2 => (prop::sample::select(&[(0usize, 1usize), (0, 2), (1, 2)]), 2i64..9)
            .prop_map(|((a, b), min)| GuardCombo3::PartialPair(a, b, min)),
        2 => prop::sample::select(&[(0usize, 1usize), (0, 2), (1, 2)])
            .prop_map(|(a, b)| GuardCombo3::PartialPairOrder(a, b)),
        2 => Just(GuardCombo3::WholeThreshold),
        2 => (2i64..4, 0i64..3).prop_map(|(m, r)| GuardCombo3::WholeMod(m, r % m)),
        2 => (prop::sample::select(&[(0usize, 2usize), (1, 2)]), 2i64..8)
            .prop_map(|((a, b), min)| GuardCombo3::ParamAndPartial(a, b, min)),
        2 => (0usize..3, 0i64..2).prop_map(|(a, r)| GuardCombo3::SingleAndWhole(a, r)),
    ]
}

fn expand_guard_combo3(combo: &GuardCombo3) -> Vec<GuardSpec> {
    match *combo {
        GuardCombo3::None => vec![],
        GuardCombo3::ParamOnly => vec![GuardSpec::ParamGate],
        GuardCombo3::ParamThreshold(min) => vec![GuardSpec::ParamThresholdAtLeast(min)],
        GuardCombo3::SingleArc(arc, modulus, rem) => {
            vec![GuardSpec::SingleArcWeightMod { arc, modulus, rem }]
        }
        GuardCombo3::PartialPair(a, b, min_sum) => {
            vec![GuardSpec::PairSumAtLeast { a, b, min_sum }]
        }
        GuardCombo3::PartialPairOrder(a, b) => vec![GuardSpec::PairFirstWeightLe { a, b }],
        GuardCombo3::WholeThreshold => vec![GuardSpec::Whole3SumAtMostThreshold],
        GuardCombo3::WholeMod(modulus, rem) => vec![GuardSpec::Whole3SumMod { modulus, rem }],
        GuardCombo3::ParamAndPartial(a, b, min_sum) => vec![
            GuardSpec::ParamGate,
            GuardSpec::PairSumAtLeast { a, b, min_sum },
        ],
        GuardCombo3::SingleAndWhole(arc, rem) => vec![
            GuardSpec::SingleArcWeightMod {
                arc,
                modulus: 2,
                rem,
            },
            GuardSpec::Whole3SumAtMostThreshold,
        ],
    }
}

/// Build a 3-arc single-token transition supporting every combination of
/// `TakeArc` and `ReadArc` across the 3 input arcs.
#[allow(clippy::too_many_arguments)]
fn build_3_single_arc_transition(
    b: &mut NetBuilder,
    places: &[PlaceRef<Item>; 3],
    arc_places: [usize; 3],
    is_read: [bool; 3],
    filters: &[FilterSpec; 3],
    same_keys: &[SameKeySpec],
    guards: &[GuardSpec],
    auto_concurrency: u32,
) -> TransitionId {
    let names = ["a0", "a1", "a2"];
    let shapes = [GuardArgShape::One; 3];
    let make_take = |i: usize| {
        let arc = TakeArc::new(places[arc_places[i]]);
        match filters[i].to_filter(&format!("f{i}")) {
            Some(f) => arc.filter(f).named(names[i]),
            None => arc.named(names[i]),
        }
    };
    let make_read = |i: usize| {
        let arc = ReadArc::new(places[arc_places[i]]);
        match filters[i].to_filter(&format!("f{i}")) {
            Some(f) => arc.filter(f).named(names[i]),
            None => arc.named(names[i]),
        }
    };
    let mut tb = match is_read {
        [false, false, false] => b.transition(
            "T",
            (make_take(0), make_take(1), make_take(2)),
            (),
            |_: Lent<Item>, _: Lent<Item>, _: Lent<Item>| (),
        ),
        [false, false, true] => b.transition(
            "T",
            (make_take(0), make_take(1), make_read(2)),
            (),
            |_: Lent<Item>, _: Lent<Item>, _: &Item| (),
        ),
        [false, true, false] => b.transition(
            "T",
            (make_take(0), make_read(1), make_take(2)),
            (),
            |_: Lent<Item>, _: &Item, _: Lent<Item>| (),
        ),
        [false, true, true] => b.transition(
            "T",
            (make_take(0), make_read(1), make_read(2)),
            (),
            |_: Lent<Item>, _: &Item, _: &Item| (),
        ),
        [true, false, false] => b.transition(
            "T",
            (make_read(0), make_take(1), make_take(2)),
            (),
            |_: &Item, _: Lent<Item>, _: Lent<Item>| (),
        ),
        [true, false, true] => b.transition(
            "T",
            (make_read(0), make_take(1), make_read(2)),
            (),
            |_: &Item, _: Lent<Item>, _: &Item| (),
        ),
        [true, true, false] => b.transition(
            "T",
            (make_read(0), make_read(1), make_take(2)),
            (),
            |_: &Item, _: &Item, _: Lent<Item>| (),
        ),
        [true, true, true] => b.transition(
            "T",
            (make_read(0), make_read(1), make_read(2)),
            (),
            |_: &Item, _: &Item, _: &Item| (),
        ),
    };
    tb.inline().auto_concurrency(auto_concurrency);
    attach_guards(&mut tb, same_keys, guards, &names, &shapes, "t");
    tb.id()
}

proptest! {
    #![proptest_config(seeded(96))]

    /// Multi-arc binding search with take/read, shared places, `same_key`
    /// (single, star, double-key, optional keys), filters (standard, param,
    /// compound, designer), and guards (param-only, single-arc, partial-arc,
    /// whole-binding). Verifies enabledness, chosen binding, enabling degree,
    /// and exact firing consumption against the brute-force oracle.
    #[test]
    fn take_read_same_key_filters_and_guards(
        p0_tokens in prop::collection::vec(arb_item(), 0..=5),
        p1_tokens in prop::collection::vec(arb_item(), 0..=5),
        p2_tokens in prop::collection::vec(arb_item(), 0..=5),
        params in arb_params(),
        is_read in [any::<bool>(), any::<bool>(), any::<bool>()],
        share_mode in 0u8..4,
        sk_pattern in arb_same_key_pattern(),
        filters in [arb_filter(), arb_filter(), arb_filter()],
        guard_combo in arb_guard_combo3(),
        auto_concurrency in 1u32..=4,
        new_gate in any::<bool>(),
        new_min_weight in 0i64..6,
        new_target_zone in arb_zone_param(),
        new_threshold in 2i64..15,
    ) {
        // Any arcs may share a place, the arcs of a `same_key` among them.
        let same_keys: Vec<SameKeySpec> = match sk_pattern {
            SameKeyPattern::None => vec![],
            SameKeyPattern::Pair01(k, s) => vec![SameKeySpec {
                first_arc: 0,
                first_key: k,
                second_arc: 1,
                second_key: k,
                swap_order: s,
            }],
            SameKeyPattern::Pair02(k, s) => vec![SameKeySpec {
                first_arc: 0,
                first_key: k,
                second_arc: 2,
                second_key: k,
                swap_order: s,
            }],
            SameKeyPattern::Pair12(k, s) => vec![SameKeySpec {
                first_arc: 1,
                first_key: k,
                second_arc: 2,
                second_key: k,
                swap_order: s,
            }],
            SameKeyPattern::Star0(k1, k2, s) => vec![
                SameKeySpec {
                    first_arc: 0,
                    first_key: k1,
                    second_arc: 1,
                    second_key: k1,
                    swap_order: s,
                },
                SameKeySpec {
                    first_arc: 0,
                    first_key: k2,
                    second_arc: 2,
                    second_key: k2,
                    swap_order: !s,
                },
            ],
            SameKeyPattern::Double01(s) => vec![
                SameKeySpec {
                    first_arc: 0,
                    first_key: KeyField::Zone,
                    second_arc: 1,
                    second_key: KeyField::Zone,
                    swap_order: s,
                },
                SameKeySpec {
                    first_arc: 0,
                    first_key: KeyField::Urgent,
                    second_arc: 1,
                    second_key: KeyField::Urgent,
                    swap_order: !s,
                },
            ],
        };

        let arc_places = match share_mode {
            1 => [0, 0, 2],
            2 => [0, 1, 1],
            3 => [0, 0, 0],
            _ => [0, 1, 2],
        };

        let guards = expand_guard_combo3(&guard_combo);

        let mut b = NetBuilder::new();
        b.exposed();
        let p0 = declare_item_place(&mut b, "P0");
        let p1 = declare_item_place(&mut b, "P1");
        let p2 = declare_item_place(&mut b, "P2");
        let place_refs = [p0, p1, p2];
        let limits = [(0, None); 3];
        declare_params(&mut b, &params);
        b.seed(p0, p0_tokens);
        b.seed(p1, p1_tokens);
        b.seed(p2, p2_tokens);

        let t_id = build_3_single_arc_transition(
            &mut b,
            &place_refs,
            arc_places,
            is_read,
            &filters,
            &same_keys,
            &guards,
            auto_concurrency,
        );

        let mut net = b.build().expect("valid 3-arc net");
        net.check_kept_answers(true);
        net.record_events(true);

        let oracle_t = OracleTransition {
            inputs: (0..3)
                .map(|i| OracleInputArc {
                    place: arc_places[i],
                    kind: if is_read[i] {
                        OracleArcKind::Read {
                            count: 1,
                            filter: filters[i].clone(),
                        }
                    } else {
                        OracleArcKind::Take {
                            count: 1,
                            filter: filters[i].clone(),
                        }
                    },
                })
                .collect(),
            outputs: vec![],
            same_keys,
            guards,
            auto_concurrency,
            batch: None,
            switched_on: true,
            placed: false,
        };

        check_against_oracle(&mut net, t_id, &place_refs, &limits, &params, &oracle_t, true)?;

        // Mutate parameters and verify kept answers and oracle agreement again.
        let mut params2 = params;
        params2.gate = new_gate;
        params2.min_weight = new_min_weight;
        params2.target_zone = new_target_zone;
        params2.threshold = new_threshold;
        net.set_param("gate", params2.gate).unwrap();
        net.set_param("min_weight", params2.min_weight).unwrap();
        net.set_param("target_zone", params2.target_zone.map(str::to_owned))
            .unwrap();
        net.set_param("threshold", params2.threshold).unwrap();

        check_against_oracle(&mut net, t_id, &place_refs, &limits, &params2, &oracle_t, true)?;
    }
}

// ----- Property 2: weighted arcs and shared places ---------------------------

proptest! {
    #![proptest_config(seeded(96))]

    /// Weighted `TakeArc` and `ReadArc` (`list_of(n)`) combined with shared places
    /// (two or three arcs, takes and reads in any mix, drawing distinct tokens
    /// from one place), filters, and backtracking guards across weighted
    /// combinations.
    #[test]
    fn weighted_and_shared_place_binding_search(
        p0_tokens in prop::collection::vec(arb_item(), 0..=6),
        p1_tokens in prop::collection::vec(arb_item(), 0..=5),
        params in arb_params(),
        w0 in 1usize..=3,
        w1 in 1usize..=2,
        w2 in 1usize..=2,
        a1_is_read in any::<bool>(),
        // 0: Take on P0 (3-way shared!), 1: Take on P1, 2: Read on P1, 3: Read on P0
        arc2_mode in 0u8..4,
        filters in [arb_filter(), arb_filter(), arb_filter()],
        guard_combo in arb_guard_combo3(),
        auto_concurrency in 1u32..=4,
    ) {
        let mut b = NetBuilder::new();
        b.exposed();
        let p0 = declare_item_place(&mut b, "P0");
        let p1 = declare_item_place(&mut b, "P1");
        let place_refs = [p0, p1];
        let limits = [(0, None); 2];
        declare_params(&mut b, &params);
        b.seed(p0, p0_tokens);
        b.seed(p1, p1_tokens);

        let take = |place: PlaceRef<Item>, w: usize, i: usize| {
            let arc = TakeArc::new(place).list_of(w as u32);
            match filters[i].to_filter(&format!("f{i}")) {
                Some(f) => arc.filter(f).named(format!("a{i}")),
                None => arc.named(format!("a{i}")),
            }
        };
        let read = |place: PlaceRef<Item>, w: usize, i: usize| {
            let arc = ReadArc::new(place).list_of(w as u32);
            match filters[i].to_filter(&format!("f{i}")) {
                Some(f) => arc.filter(f).named(format!("a{i}")),
                None => arc.named(format!("a{i}")),
            }
        };

        let guards = expand_guard_combo3(&guard_combo);
        let names = ["a0", "a1", "a2"];
        let shapes = [GuardArgShape::Slice; 3];
        let (arc2_place, arc2_is_read) = match arc2_mode {
            0 => (0usize, false),
            1 => (1, false),
            2 => (1, true),
            _ => (0, true),
        };
        let a0 = take(p0, w0, 0);
        macro_rules! weighted {
            ($a1:expr, $a2:expr, $function:expr) => {{
                let mut tb = b.transition("Weighted", (a0, $a1, $a2), (), $function);
                tb.inline().auto_concurrency(auto_concurrency);
                attach_guards(&mut tb, &[], &guards, &names, &shapes, "w");
                tb.id()
            }};
        }
        let p2 = place_refs[arc2_place];
        let t_id = match (a1_is_read, arc2_is_read) {
            (false, false) => weighted!(
                take(p0, w1, 1),
                take(p2, w2, 2),
                |_: Vec<Lent<Item>>, _: Vec<Lent<Item>>, _: Vec<Lent<Item>>| ()
            ),
            (false, true) => weighted!(
                take(p0, w1, 1),
                read(p2, w2, 2),
                |_: Vec<Lent<Item>>, _: Vec<Lent<Item>>, _: Vec<&Item>| ()
            ),
            (true, false) => weighted!(
                read(p0, w1, 1),
                take(p2, w2, 2),
                |_: Vec<Lent<Item>>, _: Vec<&Item>, _: Vec<Lent<Item>>| ()
            ),
            (true, true) => weighted!(
                read(p0, w1, 1),
                read(p2, w2, 2),
                |_: Vec<Lent<Item>>, _: Vec<&Item>, _: Vec<&Item>| ()
            ),
        };

        let mut net = b.build().expect("valid weighted net");
        net.check_kept_answers(true);
        net.record_events(true);

        let kind = |is_read: bool, count: usize, i: usize| {
            let filter = filters[i].clone();
            if is_read {
                OracleArcKind::Read { count, filter }
            } else {
                OracleArcKind::Take { count, filter }
            }
        };
        let oracle_t = OracleTransition {
            inputs: vec![
                OracleInputArc {
                    place: 0,
                    kind: kind(false, w0, 0),
                },
                OracleInputArc {
                    place: 0,
                    kind: kind(a1_is_read, w1, 1),
                },
                OracleInputArc {
                    place: arc2_place,
                    kind: kind(arc2_is_read, w2, 2),
                },
            ],
            outputs: vec![],
            same_keys: vec![],
            guards,
            auto_concurrency,
            batch: None,
            switched_on: true,
            placed: false,
        };

        check_against_oracle(&mut net, t_id, &place_refs, &limits, &params, &oracle_t, true)?;
    }
}

// ----- Property 3: reset, survey, and inhibitor arcs -------------------------

proptest! {
    #![proptest_config(seeded(96))]

    /// Reset, survey, and inhibitor arcs combined with take/read arcs, per-token
    /// filters, `filter_all` closures, `at_least` minimums, inhibitors sharing
    /// places with reset/survey/take/read arcs, a survey and a take or read
    /// sharing the reset arc's place or the survey's, and guards over all
    /// three arcs.
    #[test]
    fn reset_survey_inhibitor_with_take_read_and_filters(
        p0_tokens in prop::collection::vec(arb_item(), 0..=5),
        p1_tokens in prop::collection::vec(arb_item(), 0..=5),
        p2_tokens in prop::collection::vec(arb_item(), 0..=5),
        p3_tokens in prop::collection::vec(arb_item(), 0..=4),
        params in arb_params(),
        reset_at_least in 0u32..=2,
        survey_at_least in 0u32..=2,
        reset_filter in arb_all_filter(),
        survey_filter in arb_all_filter(),
        third_is_read in any::<bool>(),
        survey_on_p0 in any::<bool>(),
        // 0: P2 alone, 1: beside the reset on P0, 2: on P1, beside the survey where it is there
        third_at in 0usize..3,
        third_weight in 1u32..=2,
        third_filter in arb_filter(),
        inh1_place in 0usize..4,
        inh1_count in 1u32..=4,
        inh1_filter in arb_filter(),
        has_inh2 in any::<bool>(),
        inh2_place in 0usize..4,
        inh2_count in 1u32..=3,
        inh2_filter in arb_filter(),
        guard_combo in arb_guard_combo3(),
        auto_concurrency in 1u32..=4,
    ) {
        let mut b = NetBuilder::new();
        b.exposed();
        let p0 = declare_item_place(&mut b, "P0");
        let p1 = declare_item_place(&mut b, "P1");
        let p2 = declare_item_place(&mut b, "P2");
        let p3 = declare_item_place(&mut b, "P3");
        let place_refs = [p0, p1, p2, p3];
        let limits = [(0, None); 4];
        declare_params(&mut b, &params);
        b.seed(p0, p0_tokens);
        b.seed(p1, p1_tokens);
        b.seed(p2, p2_tokens);
        b.seed(p3, p3_tokens);

        let reset_arc = reset_filter
            .apply_reset(ResetArc::new(p0).at_least(reset_at_least), "f_reset")
            .named("a0");
        let survey_place = if survey_on_p0 { 0 } else { 1 };
        let third_place = [2, 0, 1][third_at];
        let survey_arc = survey_filter
            .apply_survey(
                SurveyArc::new(place_refs[survey_place]).at_least(survey_at_least),
                "f_survey",
            )
            .named("a1");

        let guards = expand_guard_combo3(&guard_combo);
        let names = ["a0", "a1", "a2"];
        let shapes = [GuardArgShape::Slice; 3];

        let mut inh1 = InhibitorArc::new(place_refs[inh1_place]).count(inh1_count);
        if let Some(f) = inh1_filter.to_filter("f_inh1") {
            inh1 = inh1.filter(f);
        }
        let mut inh2 = InhibitorArc::new(place_refs[inh2_place]).count(inh2_count);
        if let Some(f) = inh2_filter.to_filter("f_inh2") {
            inh2 = inh2.filter(f);
        }

        let t_id = if third_is_read {
            let third_arc = {
                let arc = ReadArc::new(place_refs[third_place]).list_of(third_weight);
                match third_filter.to_filter("f_third") {
                    Some(f) => arc.filter(f).named("a2"),
                    None => arc.named("a2"),
                }
            };
            let mut tb = b.transition(
                "Sweep",
                (reset_arc, survey_arc, third_arc),
                (),
                |_: Vec<Lent<Item>>, _: Vec<&Item>, _: Vec<&Item>| (),
            );
            tb.inline()
                .auto_concurrency(auto_concurrency)
                .inhibitor(inh1.named("inh1"));
            if has_inh2 {
                tb.inhibitor(inh2.named("inh2"));
            }
            attach_guards(&mut tb, &[], &guards, &names, &shapes, "r");
            tb.id()
        } else {
            let third_arc = {
                let arc = TakeArc::new(place_refs[third_place]).list_of(third_weight);
                match third_filter.to_filter("f_third") {
                    Some(f) => arc.filter(f).named("a2"),
                    None => arc.named("a2"),
                }
            };
            let mut tb = b.transition(
                "Sweep",
                (reset_arc, survey_arc, third_arc),
                (),
                |_: Vec<Lent<Item>>, _: Vec<&Item>, _: Vec<Lent<Item>>| (),
            );
            tb.inline()
                .auto_concurrency(auto_concurrency)
                .inhibitor(inh1.named("inh1"));
            if has_inh2 {
                tb.inhibitor(inh2.named("inh2"));
            }
            attach_guards(&mut tb, &[], &guards, &names, &shapes, "r");
            tb.id()
        };

        let mut net = b.build().expect("valid reset/survey/inhibitor net");
        net.check_kept_answers(true);
        net.record_events(true);

        let mut inputs = vec![
            OracleInputArc {
                place: 0,
                kind: OracleArcKind::Reset {
                    at_least: reset_at_least as usize,
                    filter: reset_filter,
                },
            },
            OracleInputArc {
                place: survey_place,
                kind: OracleArcKind::Survey {
                    at_least: survey_at_least as usize,
                    filter: survey_filter,
                },
            },
            OracleInputArc {
                place: third_place,
                kind: if third_is_read {
                    OracleArcKind::Read {
                        count: third_weight as usize,
                        filter: third_filter,
                    }
                } else {
                    OracleArcKind::Take {
                        count: third_weight as usize,
                        filter: third_filter,
                    }
                },
            },
            OracleInputArc {
                place: inh1_place,
                kind: OracleArcKind::Inhibit {
                    count: inh1_count as usize,
                    filter: inh1_filter,
                },
            },
        ];
        if has_inh2 {
            inputs.push(OracleInputArc {
                place: inh2_place,
                kind: OracleArcKind::Inhibit {
                    count: inh2_count as usize,
                    filter: inh2_filter,
                },
            });
        }

        let oracle_t = OracleTransition {
            inputs,
            outputs: vec![],
            same_keys: vec![],
            guards,
            auto_concurrency,
            batch: None,
            switched_on: true,
            placed: false,
        };

        check_against_oracle(&mut net, t_id, &place_refs, &limits, &params, &oracle_t, true)?;
    }
}

// ----- Property 4a: place limits (minimum on inputs, capacity on outputs) ----

fn dummy_item(weight: i64) -> Item {
    Item {
        zone: Some("a"),
        weight,
        tag: Some(0),
        urgent: false,
        score_half: 0,
    }
}

proptest! {
    #![proptest_config(seeded(96))]

    /// Place `minimum` on input places (including shared places and places
    /// starting below minimum) and `capacity` on output places (including a
    /// self-loop output arc back into an input place so room needs equal
    /// `most.saturating_sub(taken)`).
    #[test]
    fn place_limits_fixed_take_and_capacity(
        mut p0_tokens in prop::collection::vec(arb_item(), 0..=6),
        p1_tokens in prop::collection::vec(arb_item(), 0..=5),
        mut out_tokens in prop::collection::vec(arb_item(), 0..=6),
        params in arb_params(),
        share_p0 in any::<bool>(),
        a1_is_read in any::<bool>(),
        w0 in 1u32..=2,
        w1 in 1u32..=2,
        p0_min in 0u32..=3,
        p0_extra_cap in prop::option::of(0u32..=4),
        p1_min in 0u32..=3,
        out_cap in 2u32..=7,
        out_most in 1u32..=3,
        out_is_range in any::<bool>(),
        has_self_loop in any::<bool>(),
        self_loop_most in 1u32..=3,
        f0 in arb_filter(),
        f1 in arb_filter(),
        has_guard in any::<bool>(),
        auto_concurrency in 1u32..=5,
    ) {
        // What the arcs take from P0, and what must stay there: its minimum,
        // and what `a1` reads where it reads P0.
        let taken_from_p0 = if share_p0 && !a1_is_read { w0 + w1 } else { w0 };
        let left_in_p0 = if share_p0 && a1_is_read { p0_min.max(w1) } else { p0_min };
        let out_most = out_most.min(out_cap);

        // Compute valid capacity for P0 if enabled:
        // must be >= max(left_in_p0 + taken_from_p0, self_loop_most if has_self_loop).
        let p0_cap: Option<u32> = p0_extra_cap.map(|extra| {
            let floor =
                (left_in_p0 + taken_from_p0).max(if has_self_loop { self_loop_most } else { 1 });
            floor + extra
        });
        if let Some(cap) = p0_cap {
            p0_tokens.truncate(cap as usize);
        }
        out_tokens.truncate(out_cap as usize);

        let mut b = NetBuilder::new();
        b.exposed();
        let p0 = declare_item_place(&mut b, "P0");
        let p1 = declare_item_place(&mut b, "P1");
        let out = declare_item_place(&mut b, "Out");
        let place_refs = [p0, p1, out];

        if p0_min > 0 {
            b.minimum(p0, p0_min);
        }
        if let Some(cap) = p0_cap {
            b.capacity(p0, cap);
        }
        if p1_min > 0 {
            b.minimum(p1, p1_min);
        }
        b.capacity(out, out_cap);

        let limits = [(p0_min, p0_cap), (p1_min, None), (0, Some(out_cap))];
        declare_params(&mut b, &params);
        b.seed(p0, p0_tokens);
        b.seed(p1, p1_tokens);
        b.seed(out, out_tokens);

        let a0 = {
            let arc = TakeArc::new(p0).list_of(w0);
            match f0.to_filter("f0") {
                Some(f) => arc.filter(f).named("a0"),
                None => arc.named("a0"),
            }
        };
        let p1_target = if share_p0 { p0 } else { p1 };
        let take_a1 = || {
            let arc = TakeArc::new(p1_target).list_of(w1);
            match f1.to_filter("f1") {
                Some(f) => arc.filter(f).named("a1"),
                None => arc.named("a1"),
            }
        };
        let read_a1 = || {
            let arc = ReadArc::new(p1_target).list_of(w1);
            match f1.to_filter("f1") {
                Some(f) => arc.filter(f).named("a1"),
                None => arc.named("a1"),
            }
        };
        let produced_out = move || {
            if out_is_range {
                vec![dummy_item(1); (out_most as usize).min(1)]
            } else {
                vec![dummy_item(1); out_most as usize]
            }
        };

        let out_arc: OutputArc<Item> = if out_is_range {
            out.named("out").at_least(0).at_most(out_most)
        } else {
            out.named("out").count(out_most)
        };

        let guards = if has_guard {
            vec![GuardSpec::Whole2SumAtMostThreshold]
        } else {
            vec![]
        };
        let names = ["a0", "a1"];
        let shapes = [GuardArgShape::Slice; 2];

        let mut oracle_outputs = vec![OracleOutputArc::new(2, OracleOutputMost::Fixed(out_most))];

        if has_self_loop {
            oracle_outputs.push(OracleOutputArc::new(0, OracleOutputMost::Fixed(self_loop_most)));
        }
        let loop_arc = || p0.named("back").at_least(0).at_most(self_loop_most);
        macro_rules! limited {
            ($a1:expr, $outputs:expr, $function:expr) => {{
                let mut tb = b.transition("Limited", (a0, $a1), $outputs, $function);
                tb.inline().auto_concurrency(auto_concurrency);
                attach_guards(&mut tb, &[], &guards, &names, &shapes, "lim");
                tb.id()
            }};
        }
        let t_id = match (has_self_loop, a1_is_read) {
            (true, false) => limited!(
                take_a1(),
                (out_arc, loop_arc()),
                move |_: Vec<Lent<Item>>, _: Vec<Lent<Item>>| {
                    (produced_out(), vec![dummy_item(2); 1])
                }
            ),
            (true, true) => limited!(
                read_a1(),
                (out_arc, loop_arc()),
                move |_: Vec<Lent<Item>>, _: Vec<&Item>| (produced_out(), vec![dummy_item(2); 1])
            ),
            (false, false) => limited!(
                take_a1(),
                (out_arc,),
                move |_: Vec<Lent<Item>>, _: Vec<Lent<Item>>| (produced_out(),)
            ),
            (false, true) => limited!(
                read_a1(),
                (out_arc,),
                move |_: Vec<Lent<Item>>, _: Vec<&Item>| (produced_out(),)
            ),
        };

        let mut net = b.build().expect("valid place-limits net");
        net.check_kept_answers(true);
        net.record_events(true);

        let oracle_t = OracleTransition {
            inputs: vec![
                OracleInputArc {
                    place: 0,
                    kind: OracleArcKind::Take {
                        count: w0 as usize,
                        filter: f0,
                    },
                },
                OracleInputArc {
                    place: if share_p0 { 0 } else { 1 },
                    kind: if a1_is_read {
                        OracleArcKind::Read {
                            count: w1 as usize,
                            filter: f1,
                        }
                    } else {
                        OracleArcKind::Take {
                            count: w1 as usize,
                            filter: f1,
                        }
                    },
                },
            ],
            outputs: oracle_outputs,
            same_keys: vec![],
            guards,
            auto_concurrency,
            batch: None,
            switched_on: true,
            placed: false,
        };

        check_against_oracle(&mut net, t_id, &place_refs, &limits, &params, &oracle_t, true)?;
    }
}

// ----- Property 4b: reset arc truncated by minimum and output capacity -------

proptest! {
    #![proptest_config(seeded(96))]

    /// A `ResetArc` whose taken count is bounded by its own place's `minimum`
    /// and/or by an output arc `as_many_as("reset")` into a capacity-limited place
    /// (distinct place, another input place where a fixed `TakeArc` frees room, or
    /// its own place where a self-loop sets no bound), and by what a take or a
    /// survey beside it on its own place chose. With `extra_out`, a second
    /// output arc goes into that place too: the reset arc's tokens passed on
    /// beside new ones, the take's passed on beside the copies, or the reset
    /// arc's passed on beside its copies, so that it shares the room with
    /// another arc that follows it. With `interleave` as well, a placement
    /// function lists the two arcs' tokens in turn, and they arrive so.
    #[test]
    fn place_limits_reset_arc_truncation(
        p0_tokens in prop::collection::vec(arb_item(), 0..=6),
        mut p1_tokens in prop::collection::vec(arb_item(), 0..=5),
        mut out_tokens in prop::collection::vec(arb_item(), 0..=5),
        params in arb_params(),
        p0_min in 0u32..=3,
        reset_at_least in 0u32..=2,
        reset_filter in arb_all_filter(),
        take_w in 1u32..=2,
        second_is_survey in any::<bool>(),
        second_on_p0 in any::<bool>(),
        p1_min in 0u32..=2,
        p1_extra_cap in 0u32..=3,
        out_cap in 2u32..=6,
        target_mode in 0u8..3, // 0: Out (capacity), 1: P1 (shares with Take/Survey), 2: P0 (self-loop!)
        auto_concurrency in 1u32..=4,
        extra_out in 0u8..4, // 0: none, 1: new beside reset passed on, 2: take passed on, 3: reset passed on
        extra_new in 1u32..=2,
        interleave in any::<bool>(),
    ) {
        // Mode 2 passes on the take, so it needs one.
        let extra_out = if extra_out == 2 && second_is_survey { 0 } else { extra_out };
        // What the second output arc carries at most, beside the reset
        // arc's least.
        let extra_most = match extra_out {
            1 => extra_new,
            2 => take_w,
            3 => reset_at_least,
            _ => 0,
        };
        let p1_cap = (p1_min + take_w).max(reset_at_least + extra_most).max(1) + p1_extra_cap;
        p1_tokens.truncate(p1_cap as usize);
        let out_cap = out_cap.max(reset_at_least + extra_most).max(1);
        out_tokens.truncate(out_cap as usize);

        let mut b = NetBuilder::new();
        b.exposed();
        let p0 = declare_item_place(&mut b, "P0");
        let p1 = declare_item_place(&mut b, "P1");
        let out = declare_item_place(&mut b, "Out");
        let place_refs = [p0, p1, out];

        if p0_min > 0 {
            b.minimum(p0, p0_min);
        }
        if p1_min > 0 {
            b.minimum(p1, p1_min);
        }
        b.capacity(p1, p1_cap);
        b.capacity(out, out_cap);

        let limits = [(p0_min, None), (p1_min, Some(p1_cap)), (0, Some(out_cap))];
        declare_params(&mut b, &params);
        b.seed(p0, p0_tokens);
        b.seed(p1, p1_tokens);
        b.seed(out, out_tokens);

        let reset_arc = reset_filter
            .apply_reset(ResetArc::new(p0).at_least(reset_at_least), "f_reset")
            .named("reset");

        let (dest_idx, dest_place) = match target_mode {
            0 => (2usize, out),
            1 => (1usize, p1),
            _ => (0usize, p0),
        };
        let copies = |reset: &[Lent<Item>]| -> Vec<Item> {
            reset.iter().map(|it| (**it).clone()).collect()
        };
        let passed = |reset: Vec<Lent<Item>>| -> Vec<PassOn<Item>> {
            reset.into_iter().map(Lent::pass_on).collect()
        };
        let fresh = Item {
            zone: None,
            weight: 0,
            tag: None,
            urgent: false,
            score_half: 0,
        };
        let moved = dest_place.named("moved");
        let interleave = interleave && extra_out != 0;
        macro_rules! drain {
            ($second:expr, $outputs:expr, $function:expr) => {
                b.transition("Drain", (reset_arc, $second), $outputs, $function)
                    .inline()
                    .auto_concurrency(auto_concurrency)
                    .id()
            };
        }
        // Two output arcs, their tokens given by `$function` as a pair of
        // lists, landing arc by arc, or, with `interleave`, by a placement
        // function that lists them in turn.
        macro_rules! drain_two {
            ($second:expr, ($first_out:expr, $second_out:expr), $function:expr, $given:ty) => {{
                let (first_out, second_out) = ($first_out, $second_out);
                if interleave {
                    let (to_first, to_second) = (first_out.arc_ref(), second_out.arc_ref());
                    drain!(
                        $second,
                        (first_out, second_out),
                        ($function).placement_function("in_turn", move |(firsts, seconds): $given| {
                            in_turn((&to_first, firsts), (&to_second, seconds))
                        })
                    )
                } else {
                    drain!($second, (first_out, second_out), $function)
                }
            }};
        }
        let second_on = if second_on_p0 { p0 } else { p1 };
        let (second_kind, t_id) = if second_is_survey {
            let survey_arc = SurveyArc::new(second_on).at_least(0).named("seen");
            let id = match extra_out {
                1 => drain_two!(
                    survey_arc,
                    (moved.passing_on("reset"), dest_place.named("extra").count(extra_new)),
                    move |reset: Vec<Lent<Item>>, _: Vec<&Item>| {
                        (passed(reset), vec![fresh.clone(); extra_new as usize])
                    },
                    (Vec<PassOn<Item>>, Vec<Item>)
                ),
                3 => drain_two!(
                    survey_arc,
                    (moved.as_many_as("reset"), dest_place.named("again").passing_on("reset")),
                    move |reset: Vec<Lent<Item>>, _: Vec<&Item>| (copies(&reset), passed(reset)),
                    (Vec<Item>, Vec<PassOn<Item>>)
                ),
                _ => drain!(
                    survey_arc,
                    (moved.as_many_as("reset"),),
                    move |reset: Vec<Lent<Item>>, _: Vec<&Item>| (copies(&reset),)
                ),
            };
            (
                OracleArcKind::Survey {
                    at_least: 0,
                    filter: AllFilterSpec::PerToken(FilterSpec::None),
                },
                id,
            )
        } else {
            let take_arc = TakeArc::new(second_on).list_of(take_w).named("take");
            let id = match extra_out {
                1 => drain_two!(
                    take_arc,
                    (moved.passing_on("reset"), dest_place.named("extra").count(extra_new)),
                    move |reset: Vec<Lent<Item>>, _: Vec<Lent<Item>>| {
                        (passed(reset), vec![fresh.clone(); extra_new as usize])
                    },
                    (Vec<PassOn<Item>>, Vec<Item>)
                ),
                2 => drain_two!(
                    take_arc,
                    (moved.as_many_as("reset"), dest_place.named("back").passing_on("take")),
                    move |reset: Vec<Lent<Item>>, take: Vec<Lent<Item>>| {
                        (copies(&reset), passed(take))
                    },
                    (Vec<Item>, Vec<PassOn<Item>>)
                ),
                3 => drain_two!(
                    take_arc,
                    (moved.as_many_as("reset"), dest_place.named("again").passing_on("reset")),
                    move |reset: Vec<Lent<Item>>, _: Vec<Lent<Item>>| {
                        (copies(&reset), passed(reset))
                    },
                    (Vec<Item>, Vec<PassOn<Item>>)
                ),
                _ => drain!(
                    take_arc,
                    (moved.as_many_as("reset"),),
                    move |reset: Vec<Lent<Item>>, _: Vec<Lent<Item>>| (copies(&reset),)
                ),
            };
            (
                OracleArcKind::Take {
                    count: take_w as usize,
                    filter: FilterSpec::None,
                },
                id,
            )
        };

        let mut net = b.build().expect("valid reset-limit net");
        net.check_kept_answers(true);
        net.record_events(true);

        let oracle_t = OracleTransition {
            inputs: vec![
                OracleInputArc {
                    place: 0,
                    kind: OracleArcKind::Reset {
                        at_least: reset_at_least as usize,
                        filter: reset_filter,
                    },
                },
                OracleInputArc {
                    place: usize::from(!second_on_p0),
                    kind: second_kind,
                },
            ],
            outputs: {
                let exact = |passes_on: Option<usize>, most: OracleOutputMost| OracleOutputArc {
                    place: dest_idx,
                    most,
                    passes_on,
                    exact: true,
                };
                let moved = exact(
                    (extra_out == 1).then_some(0),
                    OracleOutputMost::Took(0),
                );
                match extra_out {
                    1 => vec![moved, exact(None, OracleOutputMost::Fixed(extra_new))],
                    2 => vec![moved, exact(Some(1), OracleOutputMost::Took(1))],
                    3 => vec![moved, exact(Some(0), OracleOutputMost::Took(0))],
                    _ => vec![moved],
                }
            },
            same_keys: vec![],
            guards: vec![],
            auto_concurrency,
            batch: None,
            switched_on: true,
            placed: interleave,
        };

        check_against_oracle(&mut net, t_id, &place_refs, &limits, &params, &oracle_t, true)?;
    }
}

// ----- Property 5: batch(min..=max) bindings with limits, same_key, read, inhibitor ---

#[derive(Debug, Clone)]
enum BatchShape {
    /// Two `TakeArc.list_of(w0)` and `TakeArc.list_of(w1)` (possibly sharing P0),
    /// plus a `ReadArc` of 1 on P2 (optionally paired via `same_key` when w0 == 1).
    TakeTakeRead {
        w0: u32,
        w1: u32,
        share_p0: bool,
        same_key: Option<(usize, usize, KeyField, bool)>,
    },
    /// `ReadArc` of 1 declared BEFORE `TakeArc.list_of(1)` and `TakeArc.list_of(w2)`,
    /// testing `same_key` when Read is the earlier arc and `held_to` on later times.
    ReadTakeTake {
        w2: u32,
        same_key: Option<(KeyField, bool)>,
    },
    /// `TakeArc.list_of(w0)` + weighted `ReadArc.list_of(2)` + `SurveyArc` (with
    /// `at_least` and `filter_all`), verifying read-list and survey holding across
    /// batch times.
    /// With `read_on_p0` or `survey_on_p0`, that arc shares the take's place,
    /// the survey then reading what every time leaves.
    TakeWeightedReadSurvey {
        w0: u32,
        survey_at_least: u32,
        survey_filter: AllFilterSpec,
        read_on_p0: bool,
        survey_on_p0: bool,
    },
}

fn arb_batch_shape() -> impl Strategy<Value = BatchShape> {
    prop_oneof![
        3 => (1u32..=2, 1u32..=2, any::<bool>(), 0u8..4, arb_key_field(), any::<bool>()).prop_map(
            |(w0, w1, share_p0, sk_sel, key, swap)| {
                let (w0, w1, share_p0, same_key) = match sk_sel {
                    1 => (1, 1, false, Some((0, 1, key, swap))),
                    2 => (1, w1, false, Some((0, 2, key, swap))),
                    3 => (w0, 1, false, Some((1, 2, key, swap))),
                    _ => (w0, w1, share_p0, None),
                };
                BatchShape::TakeTakeRead {
                    w0,
                    w1,
                    share_p0,
                    same_key,
                }
            },
        ),
        2 => (1u32..=2, prop::option::of((arb_key_field(), any::<bool>()))).prop_map(
            |(w2, same_key)| BatchShape::ReadTakeTake { w2, same_key },
        ),
        2 => (1u32..=2, 0u32..=2, arb_all_filter(), any::<bool>(), any::<bool>()).prop_map(
            |(w0, survey_at_least, survey_filter, read_on_p0, survey_on_p0)| {
                BatchShape::TakeWeightedReadSurvey {
                    w0,
                    survey_at_least,
                    survey_filter,
                    read_on_p0,
                    survey_on_p0,
                }
            },
        ),
    ]
}

proptest! {
    #![proptest_config(seeded(96))]

    /// `batch(min..=max)` transitions with weighted `TakeArc`s, shared places,
    /// `ReadArc` (declared before or after `TakeArc`s), `same_key` (take-take and
    /// take-read in both orders), `InhibitorArc` (judged once), filters, guards,
    /// `minimum` on input places, `capacity` on output places (including self-loop),
    /// and `auto_concurrency`.
    #[test]
    fn batch_binding_limits_and_same_key_oracle(
        mut p0_tokens in prop::collection::vec(arb_item(), 0..=6),
        mut p1_tokens in prop::collection::vec(arb_item(), 0..=6),
        p2_tokens in prop::collection::vec(arb_item(), 0..=4),
        mut out_tokens in prop::collection::vec(arb_item(), 0..=5),
        params in arb_params(),
        shape in arb_batch_shape(),
        batch_min in 1u32..=3,
        batch_max_opt in prop::option::of(0u32..=3),
        filters in [arb_filter(), arb_filter(), arb_filter()],
        has_inh in any::<bool>(),
        inh_place in 0usize..3,
        inh_count in 1u32..=4,
        inh_filter in arb_filter(),
        guard_combo in arb_guard_combo3(),
        p0_min in 0u32..=2,
        out_extra_cap in 0u32..=6,
        out_per_time in 1u32..=2,
        self_loop in any::<bool>(),
        auto_concurrency in 1u32..=4,
    ) {
        let batch_max = batch_max_opt.map(|delta| batch_min + delta);

        // Compute valid output capacity so `out_per_time * batch_min <= out_cap`.
        let out_cap = out_per_time * batch_min + out_extra_cap;
        out_tokens.truncate(out_cap as usize);

        // If self-looping into P0, give P0 a capacity that fits both input minimum + take
        // and output_per_time * batch_min.
        let (p0_take_per_time, p0_cap) = match &shape {
            BatchShape::TakeTakeRead { w0, w1, share_p0, .. } => {
                let takes = if *share_p0 { w0 + w1 } else { *w0 };
                let cap = if self_loop {
                    let floor = (p0_min + takes * batch_min).max(out_per_time * batch_min);
                    Some(floor + out_extra_cap.min(4))
                } else {
                    None
                };
                (takes, cap)
            }
            BatchShape::ReadTakeTake { .. } => {
                let cap = if self_loop {
                    let floor = (p0_min + batch_min).max(out_per_time * batch_min);
                    Some(floor + out_extra_cap.min(4))
                } else {
                    None
                };
                (1, cap)
            }
            BatchShape::TakeWeightedReadSurvey {
                w0,
                survey_at_least,
                read_on_p0,
                survey_on_p0,
                ..
            } => {
                let cap = if self_loop {
                    // What the arcs beside the take read on P0 stays there.
                    let read = 2 * u32::from(*read_on_p0)
                        + if *survey_on_p0 { *survey_at_least } else { 0 };
                    let floor =
                        (p0_min.max(read) + w0 * batch_min).max(out_per_time * batch_min);
                    Some(floor + out_extra_cap.min(4))
                } else {
                    None
                };
                (*w0, cap)
            }
        };
        let _ = p0_take_per_time;
        if let Some(cap) = p0_cap {
            p0_tokens.truncate(cap as usize);
        }
        // Keep P1 within a small bound when ReadTakeTake uses P1 for self-loop avoidance.
        p1_tokens.truncate(6);

        let mut b = NetBuilder::new();
        b.exposed();
        let p0 = declare_item_place(&mut b, "P0");
        let p1 = declare_item_place(&mut b, "P1");
        let p2 = declare_item_place(&mut b, "P2");
        let out = declare_item_place(&mut b, "Out");
        let place_refs = [p0, p1, p2, out];

        if p0_min > 0 {
            b.minimum(p0, p0_min);
        }
        if let Some(cap) = p0_cap {
            b.capacity(p0, cap);
        }
        b.capacity(out, out_cap);

        let limits = [(p0_min, p0_cap), (0, None), (0, None), (0, Some(out_cap))];
        declare_params(&mut b, &params);
        b.seed(p0, p0_tokens);
        b.seed(p1, p1_tokens);
        b.seed(p2, p2_tokens);
        b.seed(out, out_tokens);

        let guards = expand_guard_combo3(&guard_combo);
        let names = ["a0", "a1", "a2"];

        let dest_place_idx = if self_loop { 0 } else { 3 };
        let dest_place = place_refs[dest_place_idx];
        let out_arc = dest_place.named("out").count(out_per_time);

        let mut inh = InhibitorArc::new(place_refs[inh_place]).count(inh_count);
        if let Some(f) = inh_filter.to_filter("f_inh") {
            inh = inh.filter(f);
        }

        let (oracle_inputs, same_keys, t_id) = match shape {
            BatchShape::TakeTakeRead {
                w0,
                w1,
                share_p0,
                same_key,
            } => {
                let a0 = {
                    let arc = TakeArc::new(p0).list_of(w0);
                    match filters[0].to_filter("f0") {
                        Some(f) => arc.filter(f).named("a0"),
                        None => arc.named("a0"),
                    }
                };
                let p1_idx = if share_p0 { 0 } else { 1 };
                let a1 = {
                    let arc = TakeArc::new(place_refs[p1_idx]).list_of(w1);
                    match filters[1].to_filter("f1") {
                        Some(f) => arc.filter(f).named("a1"),
                        None => arc.named("a1"),
                    }
                };
                let a2 = {
                    let arc = ReadArc::new(p2);
                    match filters[2].to_filter("f2") {
                        Some(f) => arc.filter(f).named("a2"),
                        None => arc.named("a2"),
                    }
                };

                let sks: Vec<SameKeySpec> = same_key
                    .into_iter()
                    .map(|(f, s, k, swap)| SameKeySpec {
                        first_arc: f,
                        first_key: k,
                        second_arc: s,
                        second_key: k,
                        swap_order: swap,
                    })
                    .collect();

                let shapes = [GuardArgShape::Slice, GuardArgShape::Slice, GuardArgShape::One];
                let mut tb = b.transition(
                    "Batch",
                    (a0, a1, a2),
                    (out_arc,),
                    move |x0: Vec<Lent<Item>>, _: Vec<Lent<Item>>, _: &Item| {
                        let times = x0.len() / (w0 as usize);
                        (vec![dummy_item(1); times * (out_per_time as usize)],)
                    },
                );
                tb.inline()
                    .auto_concurrency(auto_concurrency)
                    .batch_at_least(batch_min.into());
                if let Some(max) = batch_max {
                    tb.batch_at_most(max.into());
                }
                if has_inh {
                    tb.inhibitor(inh.named("inh"));
                }
                attach_guards(&mut tb, &sks, &guards, &names, &shapes, "b");
                let id = tb.id();

                let mut inputs = vec![
                    OracleInputArc {
                        place: 0,
                        kind: OracleArcKind::Take {
                            count: w0 as usize,
                            filter: filters[0].clone(),
                        },
                    },
                    OracleInputArc {
                        place: p1_idx,
                        kind: OracleArcKind::Take {
                            count: w1 as usize,
                            filter: filters[1].clone(),
                        },
                    },
                    OracleInputArc {
                        place: 2,
                        kind: OracleArcKind::Read {
                            count: 1,
                            filter: filters[2].clone(),
                        },
                    },
                ];
                if has_inh {
                    inputs.push(OracleInputArc {
                        place: inh_place,
                        kind: OracleArcKind::Inhibit {
                            count: inh_count as usize,
                            filter: inh_filter.clone(),
                        },
                    });
                }
                (inputs, sks, id)
            }
            BatchShape::ReadTakeTake { w2, same_key } => {
                // Arc 0: ReadArc on P2, Arc 1: TakeArc.list_of(1) on P0, Arc 2: TakeArc.list_of(w2) on P1.
                let a0 = {
                    let arc = ReadArc::new(p2);
                    match filters[0].to_filter("f0") {
                        Some(f) => arc.filter(f).named("a0"),
                        None => arc.named("a0"),
                    }
                };
                let a1 = {
                    let arc = TakeArc::new(p0).list_of(1);
                    match filters[1].to_filter("f1") {
                        Some(f) => arc.filter(f).named("a1"),
                        None => arc.named("a1"),
                    }
                };
                let a2 = {
                    let arc = TakeArc::new(p1).list_of(w2);
                    match filters[2].to_filter("f2") {
                        Some(f) => arc.filter(f).named("a2"),
                        None => arc.named("a2"),
                    }
                };

                let sks: Vec<SameKeySpec> = same_key
                    .into_iter()
                    .map(|(k, swap)| SameKeySpec {
                        first_arc: 0,
                        first_key: k,
                        second_arc: 1,
                        second_key: k,
                        swap_order: swap,
                    })
                    .collect();

                let shapes = [GuardArgShape::One, GuardArgShape::Slice, GuardArgShape::Slice];
                let mut tb = b.transition(
                    "Batch",
                    (a0, a1, a2),
                    (out_arc,),
                    move |_: &Item, x1: Vec<Lent<Item>>, _: Vec<Lent<Item>>| {
                        let times = x1.len();
                        (vec![dummy_item(1); times * (out_per_time as usize)],)
                    },
                );
                tb.inline()
                    .auto_concurrency(auto_concurrency)
                    .batch_at_least(batch_min.into());
                if let Some(max) = batch_max {
                    tb.batch_at_most(max.into());
                }
                if has_inh {
                    tb.inhibitor(inh.named("inh"));
                }
                attach_guards(&mut tb, &sks, &guards, &names, &shapes, "b");
                let id = tb.id();

                let mut inputs = vec![
                    OracleInputArc {
                        place: 2,
                        kind: OracleArcKind::Read {
                            count: 1,
                            filter: filters[0].clone(),
                        },
                    },
                    OracleInputArc {
                        place: 0,
                        kind: OracleArcKind::Take {
                            count: 1,
                            filter: filters[1].clone(),
                        },
                    },
                    OracleInputArc {
                        place: 1,
                        kind: OracleArcKind::Take {
                            count: w2 as usize,
                            filter: filters[2].clone(),
                        },
                    },
                ];
                if has_inh {
                    inputs.push(OracleInputArc {
                        place: inh_place,
                        kind: OracleArcKind::Inhibit {
                            count: inh_count as usize,
                            filter: inh_filter.clone(),
                        },
                    });
                }
                (inputs, sks, id)
            }
            BatchShape::TakeWeightedReadSurvey {
                w0,
                survey_at_least,
                survey_filter,
                read_on_p0,
                survey_on_p0,
            } => {
                let read_place = if read_on_p0 { 0 } else { 1 };
                let survey_place = if survey_on_p0 { 0 } else { 2 };
                let a0 = {
                    let arc = TakeArc::new(p0).list_of(w0);
                    match filters[0].to_filter("f0") {
                        Some(f) => arc.filter(f).named("a0"),
                        None => arc.named("a0"),
                    }
                };
                let a1 = {
                    let arc = ReadArc::new(place_refs[read_place]).list_of(2);
                    match filters[1].to_filter("f1") {
                        Some(f) => arc.filter(f).named("a1"),
                        None => arc.named("a1"),
                    }
                };
                let a2 = survey_filter
                    .apply_survey(
                        SurveyArc::new(place_refs[survey_place]).at_least(survey_at_least),
                        "f2",
                    )
                    .named("a2");

                let shapes = [
                    GuardArgShape::Slice,
                    GuardArgShape::Slice,
                    GuardArgShape::Slice,
                ];
                let mut tb = b.transition(
                    "Batch",
                    (a0, a1, a2),
                    (out_arc,),
                    move |x0: Vec<Lent<Item>>, _: Vec<&Item>, _: Vec<&Item>| {
                        let times = x0.len() / (w0 as usize);
                        (vec![dummy_item(1); times * (out_per_time as usize)],)
                    },
                );
                tb.inline()
                    .auto_concurrency(auto_concurrency)
                    .batch_at_least(batch_min.into());
                if let Some(max) = batch_max {
                    tb.batch_at_most(max.into());
                }
                if has_inh {
                    tb.inhibitor(inh.named("inh"));
                }
                attach_guards(&mut tb, &[], &guards, &names, &shapes, "b");
                let id = tb.id();

                let mut inputs = vec![
                    OracleInputArc {
                        place: 0,
                        kind: OracleArcKind::Take {
                            count: w0 as usize,
                            filter: filters[0].clone(),
                        },
                    },
                    OracleInputArc {
                        place: read_place,
                        kind: OracleArcKind::Read {
                            count: 2,
                            filter: filters[1].clone(),
                        },
                    },
                    OracleInputArc {
                        place: survey_place,
                        kind: OracleArcKind::Survey {
                            at_least: survey_at_least as usize,
                            filter: survey_filter,
                        },
                    },
                ];
                if has_inh {
                    inputs.push(OracleInputArc {
                        place: inh_place,
                        kind: OracleArcKind::Inhibit {
                            count: inh_count as usize,
                            filter: inh_filter.clone(),
                        },
                    });
                }
                (inputs, vec![], id)
            }
        };

        let mut net = b.build().expect("valid batch net");
        net.check_kept_answers(true);
        net.record_events(true);

        let oracle_t = OracleTransition {
            inputs: oracle_inputs,
            outputs: vec![OracleOutputArc::new(dest_place_idx, OracleOutputMost::Fixed(out_per_time))],
            same_keys,
            guards,
            auto_concurrency,
            batch: Some((batch_min, batch_max)),
            switched_on: true,
            placed: false,
        };

        check_against_oracle(&mut net, t_id, &place_refs, &limits, &params, &oracle_t, true)?;
    }
}

// ----- Property 5b: a batch whose take shares its place with a read or a survey ---

proptest! {
    #![proptest_config(seeded(96))]

    /// A batch transition whose `TakeArc.list_of(w)` shares its place with a
    /// `ReadArc` and a `SurveyArc`, either or both, declared before or after
    /// it, with filters, a minimum and `at_least`: the read arc's tokens are
    /// the first time's and no time takes them, and the survey reads what every
    /// time leaves, its least limiting the times.
    #[test]
    fn batch_take_beside_a_read_and_a_survey_on_its_place(
        p0_tokens in prop::collection::vec(arb_item(), 0..=8),
        params in arb_params(),
        w in 1u32..=2,
        take_filter in arb_filter(),
        read in prop::option::of((1u32..=2, arb_filter())),
        survey in prop::option::of((0u32..=3, arb_all_filter())),
        take_last in any::<bool>(),
        p0_min in 0u32..=2,
        batch_min in 1u32..=2,
        batch_max_opt in prop::option::of(0u32..=3),
        auto_concurrency in 1u32..=3,
    ) {
        let mut b = NetBuilder::new();
        b.exposed();
        let p0 = declare_item_place(&mut b, "P0");
        let place_refs = [p0];
        let limits = [(p0_min, None)];
        if p0_min > 0 {
            b.minimum(p0, p0_min);
        }
        declare_params(&mut b, &params);
        b.seed(p0, p0_tokens);

        let take = {
            let arc = TakeArc::new(p0).list_of(w);
            match take_filter.to_filter("f_take") {
                Some(f) => arc.filter(f).named("take"),
                None => arc.named("take"),
            }
        };
        let read_arc = read.as_ref().map(|(n, filter)| {
            let arc = ReadArc::new(p0).list_of(*n);
            match filter.to_filter("f_read") {
                Some(f) => arc.filter(f).named("read"),
                None => arc.named("read"),
            }
        });
        let survey_arc = survey.as_ref().map(|(at_least, filter)| {
            filter
                .apply_survey(SurveyArc::new(p0).at_least(*at_least), "f_survey")
                .named("survey")
        });
        macro_rules! batch {
            ($arcs:expr, $function:expr) => {{
                let mut tb = b.transition("Batch", $arcs, (), $function);
                tb.inline()
                    .auto_concurrency(auto_concurrency)
                    .batch_at_least(batch_min.into());
                if let Some(delta) = batch_max_opt {
                    tb.batch_at_most((batch_min + delta).into());
                }
                tb.id()
            }};
        }
        let t_id = match (read_arc, survey_arc, take_last) {
            (Some(r), Some(s), false) => batch!(
                (take, r, s),
                |_: Vec<Lent<Item>>, _: Vec<&Item>, _: Vec<&Item>| ()
            ),
            (Some(r), Some(s), true) => batch!(
                (s, r, take),
                |_: Vec<&Item>, _: Vec<&Item>, _: Vec<Lent<Item>>| ()
            ),
            (Some(r), None, false) => batch!((take, r), |_: Vec<Lent<Item>>, _: Vec<&Item>| ()),
            (Some(r), None, true) => batch!((r, take), |_: Vec<&Item>, _: Vec<Lent<Item>>| ()),
            (None, Some(s), false) => batch!((take, s), |_: Vec<Lent<Item>>, _: Vec<&Item>| ()),
            (None, Some(s), true) => batch!((s, take), |_: Vec<&Item>, _: Vec<Lent<Item>>| ()),
            (None, None, _) => batch!((take,), |_: Vec<Lent<Item>>| ()),
        };
        let mut net = b.build().expect("valid batch net");
        net.check_kept_answers(true);
        net.record_events(true);

        let take_kind = OracleInputArc {
            place: 0,
            kind: OracleArcKind::Take {
                count: w as usize,
                filter: take_filter,
            },
        };
        let mut others = Vec::new();
        if let Some((count, filter)) = read {
            others.push(OracleInputArc {
                place: 0,
                kind: OracleArcKind::Read {
                    count: count as usize,
                    filter,
                },
            });
        }
        if let Some((at_least, filter)) = survey {
            others.push(OracleInputArc {
                place: 0,
                kind: OracleArcKind::Survey {
                    at_least: at_least as usize,
                    filter,
                },
            });
        }
        let inputs = if take_last {
            others.reverse();
            others.push(take_kind);
            others
        } else {
            std::iter::once(take_kind).chain(others).collect()
        };
        let oracle_t = OracleTransition {
            inputs,
            outputs: vec![],
            same_keys: vec![],
            guards: vec![],
            auto_concurrency,
            batch: Some((batch_min, batch_max_opt.map(|delta| batch_min + delta))),
            switched_on: true,
            placed: false,
        };
        check_against_oracle(&mut net, t_id, &place_refs, &limits, &params, &oracle_t, true)?;
    }
}

// ----- Property 6: interleaved param & marking mutations with kept-answer checks ---

#[derive(Debug, Clone)]
enum MutationOp {
    Put(usize, Item),
    Remove(usize, usize),
    SetGate(bool),
    SetMinWeight(i64),
    SetTargetZone(Option<&'static str>),
    SetThreshold(i64),
    Switch(usize, bool),
    Fire(usize),
}

fn arb_mutation_op() -> impl Strategy<Value = MutationOp> {
    prop_oneof![
        3 => (0usize..4, arb_item()).prop_map(|(p, it)| MutationOp::Put(p, it)),
        2 => (0usize..4, 0usize..6).prop_map(|(p, i)| MutationOp::Remove(p, i)),
        1 => any::<bool>().prop_map(MutationOp::SetGate),
        1 => (0i64..6).prop_map(MutationOp::SetMinWeight),
        1 => arb_zone_opt().prop_map(MutationOp::SetTargetZone),
        1 => (2i64..14).prop_map(MutationOp::SetThreshold),
        1 => (0usize..2, any::<bool>()).prop_map(|(t, on)| MutationOp::Switch(t, on)),
        4 => (0usize..2).prop_map(MutationOp::Fire),
    ]
}

proptest! {
    #![proptest_config(seeded(64))]

    /// Interleaved `set_param`, `try_put`, `remove`, `switch_on`/`switch_off`,
    /// and `fire_with` operations on a net with two transitions (one single-firing
    /// `same_key` + inhibitor + guard transition, one `batch` transition with
    /// place limits). Checks `check_kept_answers(true)` and full oracle agreement
    /// after every single mutation.
    #[test]
    fn mutations_and_kept_answers_oracle(
        p0_tokens in prop::collection::vec(arb_item(), 0..=4),
        p1_tokens in prop::collection::vec(arb_item(), 0..=4),
        p2_tokens in prop::collection::vec(arb_item(), 0..=3),
        mut out_tokens in prop::collection::vec(arb_item(), 0..=4),
        mut params in arb_params(),
        ops in prop::collection::vec(arb_mutation_op(), 4..=16),
    ) {
        let p0_min = 1u32;
        let out_cap = 6u32;
        out_tokens.truncate(out_cap as usize);

        let mut b = NetBuilder::new();
        b.exposed();
        let p0 = declare_item_place(&mut b, "P0");
        let p1 = declare_item_place(&mut b, "P1");
        let p2 = declare_item_place(&mut b, "P2");
        let out = declare_item_place(&mut b, "Out");
        let place_refs = [p0, p1, p2, out];
        let limits = [(p0_min, None), (0, None), (0, None), (0, Some(out_cap))];

        b.minimum(p0, p0_min);
        b.capacity(out, out_cap);
        declare_params(&mut b, &params);
        b.seed(p0, p0_tokens);
        b.seed(p1, p1_tokens);
        b.seed(p2, p2_tokens);
        b.seed(out, out_tokens);

        // Transition 0: Take from P0 (filter weight >= min_weight) + Take from P1
        // (same_key on zone) + Read from P2 + Inhibitor on Out (count 5) + param & whole guard.
        let t0_f0 = FilterSpec::WeightCmpParam(CmpOp::Ge);
        let t0_f1 = FilterSpec::ZoneNeParam;
        let t0_f2 = FilterSpec::None;
        let t0_inh_f = FilterSpec::UrgentEq(true);
        let t0_sks = vec![SameKeySpec {
            first_arc: 0,
            first_key: KeyField::Zone,
            second_arc: 1,
            second_key: KeyField::Zone,
            swap_order: false,
        }];
        let t0_guards = vec![GuardSpec::ParamGate, GuardSpec::Whole3SumAtMostThreshold];

        let mut tb0 = b.transition(
            "Match",
            (
                TakeArc::new(p0)
                    .filter(t0_f0.to_filter("t0_f0").unwrap())
                    .named("a0"),
                TakeArc::new(p1)
                    .filter(t0_f1.to_filter("t0_f1").unwrap())
                    .named("a1"),
                ReadArc::new(p2).named("a2"),
            ),
            (out.named("out").count(1),),
            |a0: Lent<Item>, _: Lent<Item>, _: &Item| ((*a0).clone(),),
        );
        tb0.inline()
            .auto_concurrency(3)
            .inhibitor(
                InhibitorArc::new(out)
                    .count(5)
                    .filter(t0_inh_f.to_filter("t0_inh").unwrap())
                    .named("calm"),
            );
        attach_guards(
            &mut tb0,
            &t0_sks,
            &t0_guards,
            &["a0", "a1", "a2"],
            &[GuardArgShape::One; 3],
            "t0",
        );
        let t0_id = tb0.id();

        // Transition 1: Batch(2..=3) taking 1 from P0 (list_of(1)) and reading 1 from P2,
        // producing 1 per time into Out (capacity 6), with same_key on zone.
        let t1_f0 = FilterSpec::None;
        let t1_f1 = FilterSpec::None;
        let t1_sks = vec![SameKeySpec {
            first_arc: 0,
            first_key: KeyField::Zone,
            second_arc: 1,
            second_key: KeyField::Zone,
            swap_order: false,
        }];
        let t1_guards = vec![GuardSpec::Whole2SumAtMostThreshold];

        let mut tb1 = b.transition(
            "BatchLoad",
            (
                TakeArc::new(p0).list_of(1).named("a0"),
                ReadArc::new(p2).named("a1"),
            ),
            (out.named("out").count(1),),
            |items: Vec<Lent<Item>>, _: &Item| {
                let produced: Vec<Item> = items.iter().map(|it| (**it).clone()).collect();
                (produced,)
            },
        );
        tb1.inline()
            .auto_concurrency(2)
            .batch_at_least(2)
            .batch_at_most(3);
        attach_guards(
            &mut tb1,
            &t1_sks,
            &t1_guards,
            &["a0", "a1"],
            &[GuardArgShape::Slice, GuardArgShape::One],
            "t1",
        );
        let t1_id = tb1.id();

        let mut net = b.build().expect("valid mutation net");
        net.check_kept_answers(true);
        net.record_events(true);

        let mut oracle_ts = [
            OracleTransition {
                inputs: vec![
                    OracleInputArc {
                        place: 0,
                        kind: OracleArcKind::Take {
                            count: 1,
                            filter: t0_f0,
                        },
                    },
                    OracleInputArc {
                        place: 1,
                        kind: OracleArcKind::Take {
                            count: 1,
                            filter: t0_f1,
                        },
                    },
                    OracleInputArc {
                        place: 2,
                        kind: OracleArcKind::Read {
                            count: 1,
                            filter: t0_f2,
                        },
                    },
                    OracleInputArc {
                        place: 3,
                        kind: OracleArcKind::Inhibit {
                            count: 5,
                            filter: t0_inh_f,
                        },
                    },
                ],
                outputs: vec![OracleOutputArc::new(3, OracleOutputMost::Fixed(1))],
                same_keys: t0_sks,
                guards: t0_guards,
                auto_concurrency: 3,
                batch: None,
                switched_on: true,
                placed: false,
            },
            OracleTransition {
                inputs: vec![
                    OracleInputArc {
                        place: 0,
                        kind: OracleArcKind::Take {
                            count: 1,
                            filter: t1_f0,
                        },
                    },
                    OracleInputArc {
                        place: 2,
                        kind: OracleArcKind::Read {
                            count: 1,
                            filter: t1_f1,
                        },
                    },
                ],
                outputs: vec![OracleOutputArc::new(3, OracleOutputMost::Fixed(1))],
                same_keys: t1_sks,
                guards: t1_guards,
                auto_concurrency: 2,
                batch: Some((2, Some(3))),
                switched_on: true,
                placed: false,
            },
        ];
        let t_ids = [t0_id, t1_id];

        for i in 0..2 {
            check_against_oracle(&mut net, t_ids[i], &place_refs, &limits, &params, &oracle_ts[i], false)?;
        }

        for op in ops {
            match op {
                MutationOp::Put(p_idx, item) => {
                    let count_before = net.count(place_refs[p_idx].id()) as u32;
                    let res = net.try_put(place_refs[p_idx], item);
                    if let Some(cap) = limits[p_idx].1 {
                        if count_before >= cap {
                            prop_assert!(
                                matches!(res, Err(NetError::PlaceFull { .. })),
                                "expected PlaceFull, got {:?}",
                                res
                            );
                        } else {
                            prop_assert!(res.is_ok(), "expected Ok, got {:?}", res);
                        }
                    } else {
                        prop_assert!(res.is_ok(), "expected Ok, got {:?}", res);
                    }
                }
                MutationOp::Remove(p_idx, idx) => {
                    let ids: Vec<TokenId> =
                        net.tokens(place_refs[p_idx].id()).map(|(id, _)| id).collect();
                    if !ids.is_empty() {
                        let target = ids[idx % ids.len()];
                        let count_before = ids.len() as u32;
                        let res = net.remove(place_refs[p_idx].id(), target);
                        let min = limits[p_idx].0;
                        if count_before.saturating_sub(1) < min {
                            prop_assert!(
                                matches!(res, Err(NetError::BelowMinimum { .. })),
                                "expected BelowMinimum, got {:?}",
                                res
                            );
                        } else {
                            prop_assert!(res.is_ok(), "expected Ok, got {:?}", res);
                        }
                    }
                }
                MutationOp::SetGate(g) => {
                    params.gate = g;
                    net.set_param("gate", g).unwrap();
                }
                MutationOp::SetMinWeight(w) => {
                    params.min_weight = w;
                    net.set_param("min_weight", w).unwrap();
                }
                MutationOp::SetTargetZone(z) => {
                    // `None` is refused where an arc's filter reads it, and the
                    // parameter keeps its value.
                    match net.set_param("target_zone", z.map(str::to_owned)) {
                        Ok(()) => params.target_zone = z,
                        Err(refused) => {
                            prop_assert!(z.is_none(), "{:?}", refused);
                            prop_assert!(
                                matches!(refused, NetError::ParamBreaksLimits { .. }),
                                "{:?}",
                                refused
                            );
                        }
                    }
                }
                MutationOp::SetThreshold(th) => {
                    params.threshold = th;
                    net.set_param("threshold", th).unwrap();
                }
                MutationOp::Switch(ti, on) => {
                    oracle_ts[ti].switched_on = on;
                    if on {
                        net.switch_on(t_ids[ti]).unwrap();
                    } else {
                        net.switch_off(t_ids[ti]).unwrap();
                    }
                }
                MutationOp::Fire(ti) => {
                    check_against_oracle(
                        &mut net,
                        t_ids[ti],
                        &place_refs,
                        &limits,
                        &params,
                        &oracle_ts[ti],
                        true,
                    )?;
                }
            }

            // After every mutation, both transitions must agree with the oracle.
            for i in 0..2 {
                check_against_oracle(
                    &mut net,
                    t_ids[i],
                    &place_refs,
                    &limits,
                    &params,
                    &oracle_ts[i],
                    false,
                )?;
            }
        }
    }
}
