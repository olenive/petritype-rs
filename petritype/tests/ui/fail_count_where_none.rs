//! A count is the weight of a take or a read arc: a reset or a survey arc
//! takes all, and a count is written before the name.

use petritype::{NetBuilder, ResetArc, SurveyArc, TakeArc};

fn main() {
    let mut b = NetBuilder::new();
    let p = b.place::<u32>("P");
    let _ = ResetArc::new(p).count(2);
    let _ = SurveyArc::new(p).count(2);
    let _ = TakeArc::new(p).named("pair").count(2);
}
