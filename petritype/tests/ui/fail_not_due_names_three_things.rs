//! A refusal of a transition not yet due names three things a program
//! reads, as one for what is due first does: the net, the transition and
//! the instant it is due. The rest it carries is for its message alone.

use petritype::NotDue;

fn told(not_due: &NotDue) {
    let _ = (not_due.net, not_due.transition, not_due.due);
    let _ = &not_due.name;
    let _ = not_due.now;
}

fn main() {}
