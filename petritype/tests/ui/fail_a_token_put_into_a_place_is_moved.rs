//! A token is in one place at a time: `put` and `extend` take the token by
//! value, so a net put into a place has moved there and cannot be put
//! again, into another place or the same one, nor given twice in one call;
//! and a value that is no net is gone from the program all the same. A net
//! moves by being taken out first, and the same data in two places is a
//! copy.

use petritype::{Net, NetBuilder};

#[derive(Debug, Clone)]
struct Label(&'static str);

fn crate_of_items() -> Net {
    let mut b = NetBuilder::new();
    b.place::<u32>("Items");
    b.build().unwrap()
}

fn main() {
    let mut b = NetBuilder::new();
    let racks = b.place_nested::<Net>("Racks");
    let labels = b.place::<Label>("Labels");
    b.exposed();
    let mut store = b.build().unwrap();

    let held = crate_of_items();
    store.put(racks, held);
    store.put(racks, held);

    let twice = crate_of_items();
    store.extend(racks, [twice, twice]);

    let label = Label("fragile");
    store.put(labels, label);
    println!("{label:?}");
}
