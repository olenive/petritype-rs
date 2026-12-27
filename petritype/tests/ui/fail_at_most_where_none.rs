//! Only an arc that takes all tokens declares `at_most`, before its name, and
//! only its least may be a net parameter.

use petritype::{InhibitorArc, NetBuilder, Parameter, ReadArc, ResetArc, SurveyArc, TakeArc};

fn main() {
    let mut b = NetBuilder::new();
    let p = b.place::<u32>("P");
    let _ = TakeArc::new(p).at_most(2);
    let _ = TakeArc::new(p).list_of(3).at_most(2);
    let _ = ReadArc::new(p).at_most(2);
    let _ = SurveyArc::new(p).at_most(Parameter::named("load"));
    let _ = InhibitorArc::new(p).at_most(2);
    let _ = SurveyArc::new(p).at_least(Parameter::named("few"));
    let _ = ResetArc::new(p).named("cases").at_most(2);
}
