//! A `Param` stands in the input tuple like an arc, anywhere in it, and the
//! transition function takes the parameter's type by value.

use petritype::{Lent, NetBuilder, Param, TakeArc};

/// Deliberately not `Debug`: a parameter type needs no such bound, and a
/// secret should not have one.
#[derive(Clone)]
struct ApiToken(String);

#[derive(Clone)]
struct Scale(u32);

fn main() {
    let mut b = NetBuilder::new();
    let urls = b.place::<String>("Urls");
    let pages = b.place::<String>("Pages");

    b.param("api_token", ApiToken(String::from("s3cret")));
    b.param("scale", Scale(2));

    b.transition(
        "Fetch",
        (Param::<Scale>::named("scale"), TakeArc::new(urls).named("urls"), Param::<ApiToken>::named("api_token")),
        (pages.named("pages"),),
        |scale: Scale, url: Lent<String>, token: ApiToken| {
            (format!("{url}?n={}&token={}", scale.0, token.0),)
        },
    );

    let net = b.build().unwrap();
    let (_, info) = net.transitions().next().unwrap();
    assert_eq!(info.inputs.len(), 1, "one arc; the parameters are not arcs");
    assert_eq!(info.params.len(), 2);
}
