//! The limits of an arc that takes all are drawn at its place end
//! (`rules/arcs.md`, Drawn): a square, hollow for a least of 0 and filled for
//! any other, and in words a least above 1 or, with a most, both limits,
//! `0..5` or `2..<load>`, a net parameter in angle brackets.

use petritype::{BindingFunction, Lent, Net, NetBuilder, Parameter, ResetArc};
use petritype_dot::dot;

type Declare = fn(ResetArc<u32>) -> ResetArc<u32>;

fn net(declare: Declare) -> Net {
    let mut b = NetBuilder::new();
    let shelf = b.place::<u32>("Shelf");
    b.param("few", 1_u32);
    b.param("load", 5_u32);
    b.transition(
        "Load",
        (declare(ResetArc::new(shelf)).named("cases"),),
        (),
        |_: Vec<Lent<u32>>| (),
    );
    b.build().expect("it builds")
}

#[test]
fn the_limits_are_drawn_on_the_arc() {
    let cases: [(Declare, &str, Option<&str>); 9] = [
        (|arc| arc, "obox", None),
        (|arc| arc.at_least(1), "box", None),
        (|arc| arc.at_least(2), "box", Some("2")),
        (|arc| arc.at_most(5), "obox", Some("0..5")),
        (|arc| arc.at_least(1).at_most(5), "box", Some("1..5")),
        (|arc| arc.at_least(2).at_most(5), "box", Some("2..5")),
        (
            |arc| arc.at_most(Parameter::named("load")),
            "obox",
            Some("0..<load>"),
        ),
        (
            |arc| arc.at_least(Parameter::named("few")),
            "box",
            Some("<few>"),
        ),
        (
            |arc| arc.at_least(Parameter::named("few")).at_most(5),
            "box",
            Some("<few>..5"),
        ),
    ];
    for (declare, square, written) in cases {
        let mut net = net(declare);
        let words = written.map_or(String::new(), |written| {
            format!(", taillabel=\"{written}\"")
        });
        let attrs = format!("dir=both, arrowtail={square}{words}]");
        let text = dot(&net);
        assert!(text.contains(&attrs), "{attrs}: {text}");
        let copy = net.snapshot().expect("a copy");
        assert_eq!(dot(&copy), text, "a snapshot is drawn alike");
        net.set_param("few", 0_u32).expect("it fits");
        assert_eq!(
            dot(&net),
            text,
            "what is declared, whatever a parameter holds"
        );
    }
}

/// Below `chosen`, where the transition's binding function decides the arc.
#[test]
fn the_limits_stand_below_what_chooses_the_tokens() {
    let mut b = NetBuilder::new();
    let shelf = b.place::<u32>("Shelf");
    b.param("low", 1_u32);
    let cases = ResetArc::new(shelf)
        .at_least(Parameter::named("low"))
        .at_most(3);
    b.transition("Load", (cases.named("cases"),), (), |_: Vec<Lent<u32>>| ())
        .binding_function(BindingFunction::as_much_as_fits("cases"));
    let text = dot(&b.build().expect("it builds"));
    let tail = "arrowtail=box, taillabel=\"chosen\\n<low>..3\"";
    assert!(text.contains(tail), "{text}");
}
