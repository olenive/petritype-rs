//! A port is a place of tokens or a quantitative place. A subnet place holds
//! a net, whose own definition marks its ports.

use petritype::NetBuilder;

fn main() {
    let mut b = NetBuilder::new();
    let level = b.subnet_place("Level 3", NetBuilder::new().build().unwrap());
    b.port(level);
}
