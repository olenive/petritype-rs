//! Only an arc that takes consumes the tokens it is handed, so only it may
//! declare that it cancels what is reserved in the nets they carry: a read,
//! a survey, a read that declares a list and an inhibitor arc may not, and
//! the refusal says so.

use petritype::{InhibitorArc, Net, NetBuilder, ReadArc, SurveyArc};

fn main() {
    let mut b = NetBuilder::new();
    let garages = b.place_nested::<Net>("Garages");
    let _ = ReadArc::new(garages).cancels_reserved();
    let _ = SurveyArc::new(garages).cancels_reserved();
    let _ = ReadArc::new(garages).list_of(2).cancels_reserved();
    let _ = InhibitorArc::new(garages).cancels_reserved();
}
