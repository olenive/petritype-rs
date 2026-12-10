//! A key given twice in `#[wiring(..)]` or `#[routed(..)]`, in one
//! attribute or across two, is refused (since 0.4.0): the second would
//! silently replace the first.

#[derive(petritype::Inputs)]
#[wiring(arcs = "First", arcs = "Second")]
struct Pricing {
    order: u32,
}

#[derive(petritype::Outputs)]
#[wiring(outputs = "First")]
#[wiring(outputs = "Second")]
struct Priced {
    order: u32,
}

#[derive(petritype::Routed)]
#[routed(crate = "::petritype", crate = "::petritype")]
enum Outcome {
    Big(u32),
}

fn main() {}
