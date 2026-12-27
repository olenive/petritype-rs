//! What a transition function may give along an arc that leaves its amount to
//! it: a number or an `Option` of one, beside tokens, in a tuple or a struct,
//! in a `Result`, and from an async function.

use petritype::{Amount, AmountArc, Lent, NetBuilder, OutputArc, Outputs, TakeArc};

#[derive(Outputs)]
struct Split {
    water: f64,
    air: Option<f64>,
    note: Option<String>,
}

fn main() {
    let mut b = NetBuilder::new();
    let papers = b.place::<String>("Papers");
    let gas = b.quantitative_place::<f64>("Gas");
    let water = b.quantitative_place::<f64>("Water");
    let count = b.quantitative_place::<i64>("Count");
    let ink = || water.put_by_function().at_least(0.1).at_most(2.0).named("ink");

    b.transition("Positions", (TakeArc::new(papers).named("paper"),),
        (ink(), papers.named("page").passing_on("paper"), count.put_by_function().at_most_any().named("pages")),
        |paper: Lent<String>| (0.5, paper.pass_on(), 1));
    b.transition("Option", (), (ink(),), || (Some(0.5),));
    b.transition("Fails", (), (ink(),), || Ok::<_, std::fmt::Error>((0.5,)));
    b.transition_async("Async", (), (ink(),), || async { (0.5,) });
    b.transition("Fields", (Amount::<f64>::named("gas"),), SplitArcs {
        water: water.put_by_function().at_most(2.0),
        air: gas.put_by_function().at_most_any(),
        note: OutputArc::new(papers).at_most(1),
    }, |gas: AmountArc<f64>| Split { water: gas.arc_amount.unwrap_or_default(), air: None, note: None })
    .amount_arc(gas.take(1.0).named("gas"));
    b.build().unwrap();
}
