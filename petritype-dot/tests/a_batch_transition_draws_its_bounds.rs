//! A transition that fires in batches has a row in its box, after its
//! auto-concurrency: `batch`, or with a bound `batch 5..any`, `batch 1..10`
//! or `batch 5..10`, with a tooltip line saying what it means. Its arcs
//! draw their numbers for one time, as any arc does: an arc that takes
//! shows its number, a 1 included, since it declares a list.
//!
//! Row 21 of the batch firing rules; rows 1 to 20 are in the core's
//! `a_batch_firing_does_its_transition_several_times`.

use petritype::{Lent, NetBuilder, TakeArc};
use petritype_dot::dot;

/// The lines of `text` that start with `id`, a node's or an arc's.
fn lines_for<'a>(text: &'a str, id: &str) -> Vec<&'a str> {
    text.lines()
        .filter(|line| line.trim_start().starts_with(id))
        .collect()
}

/// Row 21. Each of the four forms draws its row: `batch` for 1 to any,
/// `batch 5..any`, `batch 1..10` and `batch 5..10`; a transition that does
/// not fire in batches draws none. The arc of a list of 1 writes its 1.
#[test]
fn a_batch_transition_draws_a_row_for_its_bounds() {
    let forms: [(Option<u64>, Option<u64>, &str, &str); 6] = [
        (None, None, "", ""),
        (Some(1), None, "\\nbatch", ""),
        (Some(5), None, "\\nbatch 5..any", ", at least 5"),
        (None, Some(10), "\\nbatch 1..10", ", at most 10"),
        (Some(5), Some(10), "\\nbatch 5..10", ", from 5 to 10"),
        (
            Some(1 << 32),
            Some((1 << 63) - 1),
            "\\nbatch 4294967296..9223372036854775807",
            ", from 4294967296 to 9223372036854775807",
        ),
    ];
    let mut b = NetBuilder::new();
    let lumps = b.place::<u32>("Lumps");
    for (at, &(least, most, _, _)) in forms.iter().enumerate() {
        let mut throw = b.transition(
            format!("Throw {at}"),
            (TakeArc::new(lumps).list_of(1).named("lump"),),
            (),
            |_: Vec<Lent<u32>>| (),
        );
        if least.is_none() && most.is_none() && at > 0 {
            throw.batch();
        }
        if let Some(least) = least {
            throw.batch_at_least(least);
        }
        if let Some(most) = most {
            throw.batch_at_most(most);
        }
        throw.auto_concurrency(2);
    }
    let net = b.build().expect("the net builds");
    let text = dot(&net);
    for (at, (_, _, row, bounds)) in forms.iter().enumerate() {
        let node = lines_for(&text, &format!("t{at} "))[0];
        let tooltip = if row.is_empty() {
            String::new()
        } else {
            format!(
                "{row}: batch firing: each firing does the transition as many times as fit\
                 {bounds}, as one firing"
            )
        };
        assert!(
            node.ends_with(&format!(
                "label=\"Throw {at}\\n×2{row}\", tooltip=\"Throw {at}: the transition's name\\n\
                 ×2: auto-concurrency, up to 2 firings reserved, in flight or between tries at once{tooltip}\"];"
            )),
            "{node}"
        );
        let arc = lines_for(&text, &format!("p0 -> t{at} "))[0];
        assert!(arc.contains("taillabel=\"1\""), "{arc}");
    }
    assert_eq!(text, dot(&net.snapshot().expect("a snapshot")));
}

/// An arc of a fixed amount draws the amount of one time.
#[test]
fn an_arc_of_an_amount_of_a_batch_transition_draws_the_amount_of_one_time() {
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<i64>("Vat");
    b.seed_amount(vat, 50);
    let crates = b.quantitative_place::<i64>("Crates");
    b.transition("Bottle", (), (), || ())
        .amount_arc(vat.take(3).named("syrup"))
        .amount_arc(crates.put(2).named("crate"))
        .batch_at_least(5)
        .batch_at_most(10);
    let text = dot(&b.build().expect("the net builds"));
    let taking = lines_for(&text, "p0 -> t0 ")[0];
    assert!(taking.contains("taillabel=\"3\""), "{taking}");
    let putting = lines_for(&text, "t0 -> p1 ")[0];
    assert!(putting.contains("headlabel=\"2\""), "{putting}");
    let node = lines_for(&text, "t0 ")[0];
    assert!(node.contains("label=\"Bottle\\nbatch 5..10\""), "{node}");
}
