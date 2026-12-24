//! A transition function handed a `&T` by a `ReadArc`, or a `Vec<&T>` by a
//! `SurveyArc`, cannot write through it: the borrow is shared, so the token
//! stays as it was.

use petritype::{NetBuilder, SurveyArc, ReadArc};

fn main() {
    let mut b = NetBuilder::new();
    let limit = b.place::<u32>("Limit");
    let seen = b.place::<u32>("Seen");

    b.transition(
        "Look",
        (ReadArc::new(limit).named("limit"), SurveyArc::new(seen).named("seen")),
        (),
        |n: &u32, all: Vec<&u32>| {
            *n += 1;
            for m in all {
                *m += 1;
            }
        },
    );
}
