//! A refusal of a transition not yet due names four things a program reads:
//! the net, the transition, the instant it is due and the clock's reading.
//! The name it carries is for its message alone.

use petritype::NotDue;

fn told(not_due: &NotDue) {
    let _ = (not_due.net, not_due.transition, not_due.due, not_due.now);
    let _ = &not_due.name;
}

fn main() {}
