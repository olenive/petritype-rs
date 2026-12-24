//! A `Param` stands in the input tuple like an arc, anywhere in it, and the
//! transition function takes the parameter's type by value.

use petritype::{Lent, NetBuilder, Param, TakeArc};

/// Not `Debug`: a parameter type needs no such bound. With the `serde`
/// feature it is data that serde writes and reads.
#[derive(Clone)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
struct Host(String);

#[derive(Clone)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
struct Scale(u32);

fn main() {
    let mut b = NetBuilder::new();
    let urls = b.place::<String>("Urls");
    let pages = b.place::<String>("Pages");

    b.param("host", Host(String::from("example.org")));
    b.param("scale", Scale(2));

    b.transition(
        "Fetch",
        (Param::<Scale>::named("scale"), TakeArc::new(urls).named("urls"), Param::<Host>::named("host")),
        (pages.named("pages"),),
        |scale: Scale, url: Lent<String>, host: Host| {
            (format!("{}/{url}?n={}", host.0, scale.0),)
        },
    );

    let net = b.build().unwrap();
    let (_, info) = net.transitions().next().unwrap();
    assert_eq!(info.inputs.len(), 1, "one arc; the parameters are not arcs");
    assert_eq!(info.params.len(), 2);
}
