//! An async function's output distribution function is never async: one
//! that returns a future gives no outputs.

use petritype::{Distribution, Loan, NetBuilder, OutputDistribution, TakeArc};

fn main() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    let out = out.named("out").at_most(1);
    let to_out = out.arc_ref();
    b.transition_async(
        "Distributes later",
        (TakeArc::new(inbox).named("n"),),
        (out,),
        (|n: Loan<u32>| async move { *n }).output_distribution(move |n: u32| {
            let to_out = to_out.clone();
            async move { Distribution::new().along(&to_out, n) }
        }),
    );
}
