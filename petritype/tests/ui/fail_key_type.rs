//! A key's function returns a key type, whose values are one kind of key:
//! a `u64`, which an `i64` cannot always hold, is not one, nor is a
//! `KeyValue`, whose kind the type does not say.

use petritype::{KeyValue, NetBuilder};

fn main() {
    let mut b = NetBuilder::new();
    let counts = b.place::<u64>("Counts");
    b.key(counts, "count", |n: &u64| *n);
    b.key(counts, "value", |n: &u64| KeyValue::from(n.to_string()));
}
