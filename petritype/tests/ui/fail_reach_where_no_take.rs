//! A reach names the ports a transition function writes at in the nets of
//! the tokens it took, so only an arc that takes has one: a read, a survey,
//! a read that declares a list and an inhibitor arc do not, and the refusal
//! says so.

use petritype::{InhibitorArc, Net, NetBuilder, ReadArc, SurveyArc};

fn main() {
    let mut b = NetBuilder::new();
    let garages = b.place_nested::<Net>("Garages");
    let _ = ReadArc::new(garages).reaching(["Bay"]);
    let _ = SurveyArc::new(garages).reaching(["Bay"]);
    let _ = ReadArc::new(garages).list_of(2).reaching(["Bay"]);
    let _ = InhibitorArc::new(garages).reaching(["Bay"]);
}
