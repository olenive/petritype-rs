//! A count is an inhibitor arc's or an output arc's: a take or a read arc
//! says how many with `list_of`, and a reset or a survey arc takes or reads
//! all.

use petritype::{NetBuilder, ReadArc, ResetArc, SurveyArc, TakeArc};

fn main() {
    let mut b = NetBuilder::new();
    let p = b.place::<u32>("P");
    let _ = TakeArc::new(p).count(2);
    let _ = ReadArc::new(p).count(1);
    let _ = TakeArc::new(p).list_of(2).count(3);
    let _ = ResetArc::new(p).count(2);
    let _ = SurveyArc::new(p).count(2);
}
