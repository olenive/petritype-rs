//! A key's kind is read off the type its function returns. An `Option` of
//! a key type is a key that may be absent, and an `Option` of that is no
//! key type at all: refused with a sentence that lists the key types.

use petritype::NetBuilder;

#[derive(Debug, Clone)]
struct Bird {
    name: String,
    ring: Option<Option<u32>>,
}

fn main() {
    let mut b = NetBuilder::new();
    let aviary = b.place::<Bird>("Aviary");
    b.key(aviary, "name", |bird: &Bird| bird.name.clone());
    b.key(aviary, "ring", |bird: &Bird| bird.ring);
}
