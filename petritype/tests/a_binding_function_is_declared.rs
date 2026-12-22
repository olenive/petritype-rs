//! A transition's binding function is made by `BindingFunction::function`,
//! by its name, the names it asks for and the arcs it gives, and declared
//! with `TransitionBuilder::binding_function`. The types of its arguments
//! say what each name hands it, read when the net is built:
//! `Candidates<'_, T>` says it decides that arc.

use petritype::{
    BindingFunction, Candidates, Lent, Level, Net, NetBuilder, ReadArc, ResetArc, SurveyArc,
    TakeArc,
};

/// Every item, whatever the order, the box and the limit.
fn share<'a>(items: Candidates<'a, u32>, _boxed: &Level<i64>) -> Option<(Vec<&'a u32>,)> {
    Some((items.to_vec(),))
}

/// What a binding function may be handed, each kind once: an arc the
/// engine picks that takes, one that reads, a survey, an arc it decides,
/// an output arc's level and a parameter.
fn every<'a>(
    order: &u32,
    label: &u64,
    notes: &[&u64],
    items: Candidates<'a, u32>,
    boxed: &Level<i64>,
    most: &usize,
) -> Option<(Vec<&'a u32>,)> {
    let _ = (order, label, notes, boxed);
    Some((items.iter().copied().take(*most).collect(),))
}

/// Says only whether anything can move: it decides no arc.
fn open(open: &bool) -> Option<()> {
    open.then_some(())
}

/// `Pack` takes an order and every item, reads a label and surveys the
/// notes, and puts the order into `Boxes`.
fn pack(binding_function: BindingFunction) -> Net {
    let mut b = NetBuilder::new();
    let orders = b.place::<u32>("Orders");
    let items = b.place::<u32>("Items");
    let labels = b.place::<u64>("Labels");
    let notes = b.place::<u64>("Notes");
    let boxes = b.place::<u32>("Boxes");
    b.param("most", 3_usize);
    b.param("open", true);
    b.seed(orders, [7]);
    b.seed(items, [1, 2, 3, 4]);
    b.seed(labels, [11]);
    b.transition(
        "Pack",
        (
            TakeArc::new(orders).named("order"),
            ReadArc::new(labels).named("label"),
            SurveyArc::new(notes).named("notes"),
            ResetArc::new(items).named("items"),
        ),
        (boxes.named("boxed"),),
        |order: Lent<u32>, _: &u64, _: Vec<&u64>, _: Vec<Lent<u32>>| (*order,),
    )
    .binding_function(binding_function);
    b.build().expect("the net builds")
}

#[test]
fn a_binding_function_keeps_its_name_what_it_asks_for_and_what_it_gives() {
    let made = BindingFunction::function("share", ("items", "boxed"), ("items",), share);
    assert_eq!(made.name(), "share");
    assert_eq!(
        made.asks(),
        ["items", "boxed"],
        "in the order of its arguments"
    );
    assert_eq!(made.gives(), ["items"], "in the order of its answer");
}

#[test]
fn two_of_one_name_are_equal_and_two_of_two_names_are_not() {
    let made = || BindingFunction::function("share", ("items", "boxed"), ("items",), share);
    assert_eq!(made(), made());
    assert_ne!(
        made(),
        BindingFunction::function("even", ("items", "boxed"), ("items",), share)
    );
}

#[test]
fn a_transition_is_given_one_and_its_net_builds() {
    pack(BindingFunction::function(
        "every",
        ("order", "label", "notes", "items", "boxed", "most"),
        ("items",),
        every,
    ));
}

#[test]
fn one_that_decides_no_arc_answers_whether_anything_can_move() {
    let made = BindingFunction::function("open", ("open",), (), open);
    assert!(made.gives().is_empty());
    pack(made);
}
