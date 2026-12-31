//! The limits an input arc that takes all tokens declares, its
//! [`at_least`](crate::ResetArc::at_least) and
//! [`at_most`](crate::ResetArc::at_most): the least and the most one firing
//! moves through it, each a whole number or a net parameter.
//!
//! What each arc declares stands beside its transition's arcs
//! ([`TransitionSlot::at_least`], [`TransitionSlot::at_most`]). The numbers
//! themselves stand in the arc's [`Count::All`], where everything that
//! chooses tokens reads them: a parameter's is read as the net is built and
//! again whenever that parameter changes ([`Net::settle_limits`]), so that no
//! search looks one up. A value that would give an arc no such limit, or a
//! least above its most, is refused before anything changes
//! ([`contradictions`]).

use std::any::Any;

use crate::AnyAmount;
use crate::arc::{Count, OutputCount};
use crate::binding_function::BindingBound;
use crate::builder::faults::Part;
use crate::error::{ArcLimit, BuildError, CriterionRefusal, FilterRefusal, NetError};
use crate::ids::TransitionId;
use crate::net::{Net, slot_of};
use crate::param::{ParamSlot, param_slot};
use crate::place::{ErasedToken, PlaceSlot};
use crate::transition::TransitionSlot;

/// Why an arc of a transition can have no such limits: the parameters that
/// are to blame, by name, none where each limit is a number, and the reason in
/// words.
pub(crate) struct Contradiction {
    /// The arc it is of, the later of two.
    pub(crate) of: Part,
    /// The arcs whose limits contradict something, among which are those that
    /// read `parameters`.
    pub(crate) limits_of: Vec<Part>,
    pub(crate) parameters: Vec<String>,
    pub(crate) why: String,
}

/// The names of the parameters the limits of the arcs of `slot` read, those of
/// tokens and then those of amounts.
pub(crate) fn parameters(slot: &TransitionSlot) -> impl Iterator<Item = &str> {
    slot.at_least
        .iter()
        .chain(&slot.at_most)
        .flatten()
        .filter_map(BindingBound::parameter)
        .chain(crate::amount_arcs::limit_parameters(slot))
}

/// `limit` as it stands, a net parameter read from `params`, which hold one
/// ([`contradictions`]).
fn read(limit: Option<&BindingBound>, params: &[ParamSlot]) -> Option<u32> {
    match limit? {
        BindingBound::Number(number) => Some(*number),
        BindingBound::Parameter(name) => {
            let value = &param_slot(params, name)?.value;
            value.downcast_ref::<u32>().copied()
        }
    }
}

/// Reads each most of `slot` as it stands in `params`: what the checks of a
/// net being built need of a most is that there is one.
pub(crate) fn settle_mosts(slot: &mut TransitionSlot, params: &[ParamSlot]) {
    for ((_, kind), most) in slot.inputs.iter_mut().zip(&slot.at_most) {
        if let Count::All { at_most, .. } = &mut kind.count {
            *at_most = read(most.as_ref(), params);
        }
    }
    slot.capped = (slot.inputs.iter()).any(|(_, kind)| kind.at_most().is_some());
}

/// Reads each limit of `slot` as it stands in `params`. Of a net being built
/// only once what no firing could ever meet has been judged, with a least that
/// is a net parameter at 0, since it may be set to one that fits.
pub(crate) fn settle(slot: &mut TransitionSlot, params: &[ParamSlot]) {
    settle_mosts(slot, params);
    for ((_, kind), least) in slot.inputs.iter_mut().zip(&slot.at_least) {
        if let Count::All { at_least, .. } = &mut kind.count {
            *at_least = read(least.as_ref(), params).unwrap_or(0);
        }
    }
}

/// Why the arcs of `slot` can have no such limits as they declare, with the
/// parameters' values as `value` gives them, each with the name of its type:
/// [`of_each_arc`] and then [`followed`].
pub(crate) fn contradictions<'v>(
    slot: &TransitionSlot,
    value: impl Fn(&str) -> Option<(&'v dyn Any, &'static str)> + Copy,
) -> Vec<Contradiction> {
    let mut found = of_each_arc(slot, value);
    found.extend(followed(slot, value));
    found
}

/// Why each arc of `slot` can have no such limits of its own, arc by arc: a
/// parameter the net lacks, one that holds no such number, a most of 0, or a least
/// above a most.
pub(crate) fn of_each_arc<'v>(
    slot: &TransitionSlot,
    value: impl Fn(&str) -> Option<(&'v dyn Any, &'static str)>,
) -> Vec<Contradiction> {
    let mut found = Vec::new();
    for (arc, (least, most)) in slot.at_least.iter().zip(&slot.at_most).enumerate() {
        let said = format!(
            "input arc {:?} of transition {:?}",
            slot.input_names[arc], slot.name
        );
        let (of, before) = (Part::Input(arc), found.len());
        // Each limit's number, or why it has none.
        let mut read = |what: &str, limit: Option<&BindingBound>, lowest: u32| -> Option<u32> {
            let name = match limit? {
                BindingBound::Number(number) if *number < lowest => {
                    found.push(Contradiction {
                        of,
                        limits_of: vec![of],
                        parameters: Vec::new(),
                        why: format!(
                            "{said} has {what}={number}; a most is a number of tokens, 1 or more"
                        ),
                    });
                    return None;
                }
                BindingBound::Number(number) => return Some(*number),
                BindingBound::Parameter(name) => name,
            };
            let why = match value(name) {
                None => String::from("which is no parameter of the net"),
                Some((value, type_name)) => match value.downcast_ref::<u32>() {
                    None => format!(
                        "of type `{type_name}`; an {what} is a whole number, {lowest} or more, of \
                         type `u32`"
                    ),
                    Some(number) if *number < lowest => {
                        format!(
                            "which holds {number}; an {what} is a whole number, {lowest} or more"
                        )
                    }
                    Some(number) => return Some(*number),
                },
            };
            found.push(Contradiction {
                of,
                limits_of: vec![of],
                parameters: vec![name.clone()],
                why: format!("{said} reads its {what} from parameter {name:?}, {why}"),
            });
            None
        };
        let (low, high) = (
            read("at_least", least.as_ref(), 0),
            read("at_most", most.as_ref(), 1),
        );
        if found.len() > before {
            continue;
        }
        let (Some(low), Some(high)) = (low, high) else {
            continue;
        };
        if low <= high {
            continue;
        }
        let named: Vec<String> = [least, most]
            .into_iter()
            .flatten()
            .filter_map(BindingBound::parameter)
            .map(str::to_owned)
            .collect();
        let above = if named.is_empty() {
            format!("has at_least={low} above at_most={high}")
        } else {
            format!("has an at_least of {low} above its at_most of {high}")
        };
        found.push(Contradiction {
            of,
            limits_of: vec![of],
            parameters: named,
            why: format!("{said} {above}, so nothing could ever move"),
        });
    }
    found
}

/// Why no firing could keep to `count`, what an output arc or an entry of a
/// reach declares, whose number follows, or whose tokens are, those of the arc
/// of every token named `followed`, which takes at most `most`: its least, or
/// its exact count, is above that.
pub(crate) fn asks_more_than_it_follows(
    count: &OutputCount,
    followed: &str,
    most: u32,
) -> Option<String> {
    let least = match count {
        OutputCount::Exactly(count) => *count,
        OutputCount::Range { at_least, .. } => *at_least,
        OutputCount::AsManyAs(_) => return None,
    };
    (least > most).then(|| {
        format!(
            "declares {count}, and input arc {followed:?} takes at most {most}: a least above its \
             most, so no firing can keep to it"
        )
    })
}

/// Each output arc of `slot`, and each entry of its reaches, that asks for
/// more than the arc of every token it follows takes, where that arc reads its
/// most from a parameter. One whose most is a number is refused with the other
/// faults of what an output arc declares, as the net is built.
pub(crate) fn followed<'v>(
    slot: &TransitionSlot,
    value: impl Fn(&str) -> Option<(&'v dyn Any, &'static str)>,
) -> Vec<Contradiction> {
    let arcs = slot.input_names.iter().zip(&slot.at_most).enumerate();
    let mosts: Vec<(usize, &str, u32)> = arcs
        .filter_map(|(arc, (_, most))| {
            let name = most.as_ref()?.parameter()?;
            // What holds no such number is told as that.
            let most = *value(name)?.0.downcast_ref::<u32>()?;
            (most > 0).then_some((arc, name, most))
        })
        .collect();
    if mosts.is_empty() {
        return Vec::new();
    }
    let judged = |of: Part, said: String, count: &OutputCount, passes_on: Option<&str>| {
        let follows = count.names().or(passes_on)?;
        let followed = |&&(arc, ..): &&(usize, _, _)| slot.input_names[arc] == follows;
        let &(arc, name, most) = mosts.iter().find(followed)?;
        let why = asks_more_than_it_follows(count, follows, most)?;
        Some(Contradiction {
            of: of.later(Part::Input(arc), slot),
            limits_of: vec![Part::Input(arc)],
            parameters: vec![name.to_owned()],
            why: format!("{said} {why}"),
        })
    };
    let outputs = (slot.output_names.iter().enumerate())
        .zip(slot.output_counts.iter().zip(&slot.passes_on))
        .filter_map(|((at, arc), (count, passes_on))| {
            let said = format!("output arc {arc:?} of transition {:?}", slot.name);
            judged(Part::Output(at), said, count, passes_on.as_deref())
        });
    let reaches = (slot.input_names.iter().enumerate())
        .zip(slot.reaches.iter())
        .flat_map(|(arc, reaches)| reaches.iter().map(move |reach| (arc, reach)))
        .filter_map(|((at, arc), reach)| {
            let said = format!(
                "arc {arc:?} of transition {:?} reaches {:?} and",
                slot.name, reach.place
            );
            judged(
                Part::Input(at),
                said,
                reach.count.as_ref()?,
                reach.passes_on.as_deref(),
            )
        });
    outputs.chain(reaches).collect()
}

/// The value of the parameter `name` of `params` as it stands, with the name
/// of its type, as [`contradictions`] reads it.
pub(crate) fn as_it_stands<'v>(
    params: &'v [ParamSlot],
    name: &str,
) -> Option<(&'v dyn Any, &'static str)> {
    param_slot(params, name).map(|slot| (&*slot.value as &dyn Any, slot.type_name))
}

/// The limits of an arc one of which reads a parameter.
struct LimitsRead {
    /// The arc's name.
    arc: String,
    limit: ArcLimit,
    /// Its least, 0 where it declares none, and its most: `None` for what is no
    /// such number.
    at_least: Option<AnyAmount>,
    at_most: Option<AnyAmount>,
}

/// The limits of the arc `arc` of `slot`, with the parameters' values as `value`
/// gives them, `None` where neither reads the parameter `name`.
fn limits_reading<'v>(
    slot: &TransitionSlot,
    arc: Part,
    name: &str,
    value: impl Fn(&str) -> Option<(&'v dyn Any, &'static str)>,
) -> Option<LimitsRead> {
    fn which<N>(limits: [Option<&BindingBound<N>>; 2], name: &str) -> Option<ArcLimit> {
        let [least, most] = limits.map(|limit| limit.and_then(BindingBound::parameter));
        match (least == Some(name), most == Some(name)) {
            (true, _) => Some(ArcLimit::AtLeast),
            (_, true) => Some(ArcLimit::AtMost),
            _ => None,
        }
    }
    match arc {
        Part::Input(at) => {
            let (least, most) = (slot.at_least[at].as_ref(), slot.at_most[at].as_ref());
            let number = |limit: &BindingBound| match limit {
                BindingBound::Number(number) => Some(*number),
                BindingBound::Parameter(name) => value(name)?.0.downcast_ref::<u32>().copied(),
            };
            let whole = |number: u32| AnyAmount::Whole(i64::from(number));
            Some(LimitsRead {
                arc: slot.input_names[at].clone(),
                limit: which([least, most], name)?,
                at_least: least.and_then(number).map(whole),
                at_most: most.and_then(number).map(whole),
            })
        }
        Part::Amount(at) => {
            let arc = &slot.amounts.as_deref()?.arcs[at];
            let chosen = arc.chosen.as_deref()?;
            let (least, most) = (chosen.at_least.as_ref(), chosen.at_most.as_ref());
            let none = match chosen.stand.0 {
                AnyAmount::Whole(_) => AnyAmount::Whole(0),
                AnyAmount::Real(_) => AnyAmount::Real(0.0),
            };
            let number = |limit: &BindingBound<AnyAmount>| match limit {
                BindingBound::Number(number) => Some(*number),
                BindingBound::Parameter(name) => {
                    let (value, _) = value(name)?;
                    let whole = value.downcast_ref::<i64>().copied().map(AnyAmount::Whole);
                    whole.or_else(|| value.downcast_ref::<f64>().copied().map(AnyAmount::Real))
                }
            };
            Some(LimitsRead {
                arc: arc.name.clone(),
                limit: which([least, most], name)?,
                at_least: least.map_or(Some(none), number),
                at_most: most.and_then(number),
            })
        }
        Part::Output(_) | Part::Setting(_) => None,
    }
}

impl Net {
    /// Each completion criterion whose standard filter compares a key with a parameter
    /// of which `holds_none` is so, with the place it names and the refusal.
    fn unfit_criteria(
        &self,
        holds_none: impl Fn(&str) -> bool,
    ) -> Vec<(&crate::CompletionCriterion, &PlaceSlot, FilterRefusal)> {
        let mut found = Vec::new();
        for criterion in self.completion_criteria() {
            let on = &self.places[criterion.place.0 as usize];
            let holder = slot_of(&self.places, criterion.place);
            if let (Some(filter), Some(holder)) = (&criterion.filter, holder) {
                let refused = filter.refusals_of_none(&holder.meta, &holds_none);
                found.extend(refused.into_iter().map(|refusal| (criterion, on, refusal)));
            }
        }
        found
    }

    /// Why the parameters may not hold `values`, given together by index: each
    /// arc of this net that would then have no such limits as it declares, by
    /// the first of them to blame, or whose standard filter could compare a key
    /// with no such value, and then each completion criterion with such a filter.
    pub(crate) fn unfit_for_arcs(&self, values: &[(usize, &ErasedToken)]) -> Vec<NetError> {
        let given = |name: &str| {
            let mut given = values.iter();
            given.find(|&&(index, _)| self.params[index].name == name)
        };
        let mut refused = Vec::new();
        for (index, slot) in self.transitions.iter().enumerate() {
            let transition = TransitionId::of(self.family(), index);
            let filters = slot.filters.iter().enumerate();
            let filters = filters.filter_map(|(arc, filter)| Some((arc, filter.as_ref()?)));
            let of_filters = filters.flat_map(|(arc, filter)| {
                let holds_none = |name: &str| {
                    given(name).is_some_and(|&(at, value)| self.params[at].is_none(&**value))
                };
                let place = slot_of(&self.places, slot.inputs[arc].0);
                let unfit = place.map(|place| filter.refusals_of_none(&place.meta, holds_none));
                unfit
                    .into_iter()
                    .flatten()
                    .map(move |refusal| (arc, refusal))
            });
            let of_filters: Vec<NetError> = of_filters
                .filter_map(|(arc, refusal)| {
                    let FilterRefusal::ParameterHoldsNone { parameter, .. } = &refusal else {
                        return None;
                    };
                    let (name, arc) = (parameter.clone(), slot.input_names[arc].clone());
                    let refused = BuildError::FilterRefused {
                        transition: slot.name.clone(),
                        arc: arc.clone(),
                        refusal: Box::new(refusal),
                        also: Box::default(),
                    };
                    Some(NetError::ParamBreaksLimits {
                        name,
                        transition,
                        arc: arc.into(),
                        limit: None,
                        at_least: None,
                        at_most: None,
                        why: refused.to_string().into(),
                        also: Box::default(),
                    })
                })
                .collect();
            if !parameters(slot).any(|name| given(name).is_some()) {
                refused.extend(of_filters);
                continue;
            }
            let value = |name: &str| match given(name) {
                Some(&(index, value)) => Some((&**value as &dyn Any, self.params[index].type_name)),
                None => as_it_stands(&self.params, name),
            };
            refused.extend(
                contradictions(slot, value)
                    .into_iter()
                    .chain(crate::amount_arcs::limits_broken(slot, &self.places, value))
                    .filter_map(|broken| {
                        let to_blame = |name: &String| given(name).is_some();
                        let name = broken.parameters.into_iter().find(to_blame)?;
                        let mut arcs = broken.limits_of.into_iter();
                        let read = arcs.find_map(|arc| limits_reading(slot, arc, &name, value))?;
                        Some(NetError::ParamBreaksLimits {
                            name,
                            transition,
                            arc: read.arc.into(),
                            limit: Some(read.limit),
                            at_least: read.at_least,
                            at_most: read.at_most,
                            why: broken.why.into(),
                            also: Box::default(),
                        })
                    }),
            );
            refused.extend(of_filters);
        }
        let holds_none =
            |name: &str| given(name).is_some_and(|&(at, value)| self.params[at].is_none(&**value));
        for (criterion, place, refusal) in self.unfit_criteria(holds_none) {
            let FilterRefusal::ParameterHoldsNone { parameter, .. } = &refusal else {
                continue;
            };
            let name = parameter.clone();
            refused.push(NetError::ParamBreaksCriterion {
                name,
                place: criterion.place,
                why: BuildError::CompletionCriterionRefused {
                    place: place.meta.name.clone(),
                    subnet: (place.meta.window).map(|window| self.place_name(window.subnet)),
                    refusal: Box::new(CriterionRefusal::Filter(refusal)),
                    also: Box::default(),
                }
                .to_string()
                .into(),
                also: Box::default(),
            });
        }
        refused
    }

    /// Reads again the limits of every arc of this net that are a parameter,
    /// one of which has changed.
    pub(crate) fn settle_limits(&mut self) {
        let params = &self.params;
        for slot in &mut self.transitions {
            if parameters(slot).next().is_some() {
                settle(slot, params);
                crate::amount_arcs::settle_limits(slot, &self.places, params);
            }
        }
    }
}
