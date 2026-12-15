//! A refusal for what is due first names three things a program reads: the
//! net, the transition and the instant it is due. The rest it carries is
//! for its message alone.

use petritype::DueFirst;

fn told(due: &DueFirst) {
    let _ = (due.net, due.transition, due.due);
    let _ = &due.name;
    let _ = &due.path;
    let _ = due.reached;
}

fn main() {}
