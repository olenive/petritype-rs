//! A list is declared on a take or a read arc: a reset or a survey arc
//! takes or reads all, and `list_of` is written before the name.

use petritype::{NetBuilder, ResetArc, SurveyArc, TakeArc};

fn main() {
    let mut b = NetBuilder::new();
    let p = b.place::<u32>("P");
    let _ = ResetArc::new(p).list_of(2);
    let _ = SurveyArc::new(p).list_of(2);
    let _ = TakeArc::new(p).named("pair").list_of(2);
}
