//! A filter over all is handed every token of its arc, so only an arc that
//! takes or reads all has one: a `ResetArc` or a `SurveyArc`. A `TakeArc` takes
//! one token, and writing one on it is the mistake this catches.

use petritype::{NetBuilder, TakeArc};

fn main() {
    let mut b = NetBuilder::new();
    let parcels = b.place::<u32>("Parcels");
    let _ = TakeArc::new(parcels).filter_all("heaviest", |weights: &[&u32]| {
        weights.iter().copied().max().into_iter().collect()
    });
}
