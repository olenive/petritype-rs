//! A binding function is drawn (`rules/enabling.md` and `rules/arcs.md`,
//! Drawn): a row in its transition's box, after the priority and above the
//! guard, names it, `binding heaviest_two` for a designer's, `binding
//! declaration order`, `binding even shares`, `binding parcels as much as
//! fits`, or `binding heaviest_two cut to limits`; and each arc it decides writes `chosen` at its
//! place end, on a line above any number and below `cancels reserved`, with
//! `nothing in flight inside`, where its filter asks for that, below both. The
//! row and the mark each have a tooltip line, in the Python renderer's
//! words.

use petritype::{
    BindingFunction, Candidates, ExternalState, Filter, Guard, Lent, Net, NetBuilder, Parameter,
    Priority, ResetArc, TakeArc,
};
use petritype_dot::{Highlight, Style, dot, dot_with};

/// The row's tooltip line, after the row.
const ROW: &str = "binding function, which says what a firing takes from each arc marked chosen";

/// The mark's tooltip line.
const MARK: &str = "chosen: the transition's binding function chooses the tokens it takes";

/// Two parcels at most, the heaviest first.
fn heaviest_two<'a>(parcels: Candidates<'a, u32>, _pallet: &u32) -> Option<(Vec<&'a u32>,)> {
    let mut heaviest = parcels.to_vec();
    heaviest.sort_by(|a, b| b.cmp(a));
    heaviest.truncate(2);
    Some((heaviest,))
}

/// What `Load` declares beside its binding function.
#[derive(Default)]
struct Declared {
    priority: bool,
    guard: bool,
    external: bool,
    /// The arc `spare` takes at least `low` and at most 3.
    limits: bool,
}

/// `Load` takes two parcels from `Shelf`, every spare from `Spares` and a
/// pallet, deciding by `binding`, with what `declared` says; the net has
/// the parameters `low`, 0, and `load`, 4.
fn loading(binding: Option<BindingFunction>, declared: &Declared) -> Net {
    let mut b = NetBuilder::new();
    let shelf = b.place::<u32>("Shelf");
    let spares = b.place::<u32>("Spares");
    let pallets = b.place::<u32>("Pallets");
    let loaded = b.place::<u32>("Loaded");
    b.param("low", 0_u32);
    b.param("load", 4_u32);
    b.seed(shelf, [3, 9, 4, 8]);
    b.seed(spares, [1]);
    b.seed(pallets, [20]);
    let mut spare = ResetArc::new(spares);
    if declared.limits {
        spare = spare.at_least(Parameter::named("low")).at_most(3);
    }
    let mut load = b.transition(
        "Load",
        (
            TakeArc::new(shelf).list_of(2).named("parcels"),
            spare.named("spare"),
            TakeArc::new(pallets).named("pallet"),
        ),
        (loaded.named("loaded"),),
        |parcels: Vec<Lent<u32>>, _spare: Vec<Lent<u32>>, _pallet: Lent<u32>| {
            (parcels.iter().map(|parcel| **parcel).sum::<u32>(),)
        },
    );
    load.inline();
    if let Some(binding) = binding {
        load.binding_function(binding);
    }
    if declared.priority {
        load.priority(Priority::number(2.0));
    }
    if declared.guard {
        load.guard(Guard::function(
            "fits",
            ("parcels", "pallet"),
            |parcels: &[&u32], pallet: &u32| parcels.iter().copied().sum::<u32>() <= *pallet,
        ));
    }
    if declared.external {
        load.reads_external_state(ExternalState::new().what("the scales"));
    }
    b.build().expect("the net builds")
}

/// The line of node `id` in `text`.
fn line_of<'a>(text: &'a str, id: &str) -> &'a str {
    text.lines()
        .find(|line| line.trim_start().starts_with(&format!("{id} ")))
        .unwrap_or_else(|| panic!("no {id}: {text}"))
}

/// The label `Load`'s box is drawn with, its rows split.
fn rows(net: &Net) -> Vec<String> {
    let text = dot(net);
    let line = line_of(&text, "t0");
    let start = line.find("label=\"").expect("a label") + "label=\"".len();
    let end = line.find("\", tooltip=").expect("a tooltip");
    line[start..end].split("\\n").map(str::to_owned).collect()
}

/// The tooltip `Load`'s box is drawn with, its lines split.
fn tooltip(net: &Net) -> Vec<String> {
    let text = dot(net);
    let line = line_of(&text, "t0");
    let start = line.find("tooltip=\"").expect("a tooltip") + "tooltip=\"".len();
    let end = line.rfind("\"];").expect("the end");
    line[start..end].split("\\n").map(str::to_owned).collect()
}

fn designer_s(name: &str) -> BindingFunction {
    BindingFunction::function(name, ("parcels", "pallet"), ("parcels",), heaviest_two)
}

#[test]
fn its_row_names_the_function_after_the_priority_and_above_the_guard() {
    let cases: Vec<(BindingFunction, &str)> = vec![
        (designer_s("heaviest_two"), "binding heaviest_two"),
        (designer_s("pick"), "binding pick"),
        (
            BindingFunction::declaration_order(&[]),
            "binding declaration order",
        ),
        (
            BindingFunction::declaration_order(&["spare"]),
            "binding declaration order",
        ),
        (
            BindingFunction::even_shares(&["spare"]),
            "binding even shares",
        ),
        (
            BindingFunction::as_much_as_fits("spare"),
            "binding spare as much as fits",
        ),
        (
            BindingFunction::cut_to_limits(
                "heaviest_two",
                ("parcels", "pallet"),
                ("parcels",),
                heaviest_two,
            ),
            "binding heaviest_two cut to limits",
        ),
    ];
    for (binding, row) in cases {
        let declared = Declared {
            priority: true,
            guard: true,
            external: false,
            limits: false,
        };
        assert_eq!(
            rows(&loading(Some(binding.clone()), &declared)),
            ["Load", "priority 2", row, "[fits]"]
        );
        assert_eq!(
            rows(&loading(Some(binding), &Declared::default())),
            ["Load", row]
        );
    }
}

#[test]
fn none_is_drawn_without_one() {
    let net = loading(None, &Declared::default());
    assert_eq!(rows(&net), ["Load"]);
    let text = dot(&net);
    assert!(
        !text.contains("binding") && !text.contains("chosen"),
        "{text}"
    );
}

#[test]
fn the_tooltip_says_what_the_row_is() {
    let net = loading(Some(designer_s("heaviest_two")), &Declared::default());
    assert_eq!(
        tooltip(&net),
        [
            "Load: the transition's name".to_owned(),
            format!("binding heaviest_two: {ROW}"),
        ]
    );
}

/// Where the transition declares that a function of it reads what the net
/// does not hold, that row's tooltip line names the binding function among
/// the functions that may.
#[test]
fn where_it_reads_external_state_the_mark_s_tooltip_line_names_it() {
    let declared = Declared {
        priority: false,
        guard: true,
        external: true,
        limits: false,
    };
    let net = loading(Some(designer_s("heaviest_two")), &declared);
    assert_eq!(
        rows(&net),
        [
            "Load",
            "binding heaviest_two",
            "[fits]",
            "reads external state: the scales"
        ]
    );
    assert_eq!(
        tooltip(&net)[3],
        "reads external state: the scales: its guard, a filter, its priority or its binding \
         function reads what the net does not hold, so the net asks again rather than keeping \
         the answer"
    );
}

/// The arc line drawn from place `from` to `Load` or another transition,
/// its attributes alone.
fn arc_attrs<'a>(text: &'a str, from: &str) -> &'a str {
    let line = text
        .lines()
        .find(|line| line.trim_start().starts_with(&format!("{from} -> ")))
        .unwrap_or_else(|| panic!("no arc from {from}: {text}"));
    let start = line.find('[').expect("attributes") + 1;
    &line[start..line.len() - 2]
}

/// The arcs `Load`'s binding function decides write `chosen`, and only
/// those: the designer's decides `parcels`, the standard one `spare`.
#[test]
fn only_the_arcs_it_decides_are_marked() {
    let plain = loading(None, &Declared::default());
    for (binding, marked) in [
        (Some(designer_s("heaviest_two")), "p0"),
        (Some(BindingFunction::even_shares(&[])), "p1"),
    ] {
        let net = loading(binding, &Declared::default());
        let text = dot(&net);
        for place in ["p0", "p1", "p2"] {
            let attrs = arc_attrs(&text, place);
            let unmarked = arc_attrs(&dot(&plain), place).to_owned();
            if place == marked {
                assert!(attrs.contains("chosen"), "{place}: {attrs}");
            } else {
                assert_eq!(attrs, unmarked, "{place}");
            }
        }
    }
}

/// One token, three, and the oldest of each arc of all.
fn first<'a>(
    one: Candidates<'a, u32>,
    three: Candidates<'a, u32>,
) -> Option<(Vec<&'a u32>, Vec<&'a u32>)> {
    Some((one[..1].to_vec(), three[..3].to_vec()))
}

/// `chosen` is written at the tail on a line above any number, beside the
/// square of an arc of all, with its tooltip line; with a filter the line
/// is dashed, as any arc with one, and the tooltip is the mark's alone,
/// since this renderer writes no filter's words.
#[test]
fn chosen_is_written_at_its_tail_on_a_line_above_any_number() {
    let mut b = NetBuilder::new();
    let names = ["One", "Three", "All", "Least1", "Least2", "Heavy"];
    let p: Vec<_> = names.iter().map(|&name| b.place::<u32>(name)).collect();
    b.key(p[5], "weight", |weight: &u32| i64::from(*weight));
    b.transition(
        "Pick",
        (
            TakeArc::new(p[0]).named("one"),
            TakeArc::new(p[1]).list_of(3).named("three"),
        ),
        (),
        |_: Lent<u32>, _: Vec<Lent<u32>>| (),
    )
    .binding_function(BindingFunction::function(
        "first",
        ("one", "three"),
        ("one", "three"),
        first,
    ));
    b.transition(
        "Share",
        (
            ResetArc::new(p[2]).named("all"),
            ResetArc::new(p[3]).at_least(1).named("least1"),
            ResetArc::new(p[4]).at_least(2).named("least2"),
        ),
        (),
        |_: Vec<Lent<u32>>, _: Vec<Lent<u32>>, _: Vec<Lent<u32>>| (),
    )
    .binding_function(BindingFunction::even_shares(&[]));
    b.transition(
        "Weigh",
        (TakeArc::new(p[5])
            .list_of(2)
            .filter(Filter::greater_than("weight", 20))
            .named("heavy"),),
        (),
        |_: Vec<Lent<u32>>| (),
    )
    .binding_function(BindingFunction::function(
        "two",
        ("heavy",),
        ("heavy",),
        two,
    ));
    let net = b.build().expect("the net builds");
    let text = dot(&net);
    let tooltip = format!("tooltip=\"{MARK}\"");
    for (place, attrs) in [
        ("p0", "color=black, penwidth=1, taillabel=\"chosen\""),
        ("p1", "color=black, penwidth=1, taillabel=\"chosen\\n3\""),
        (
            "p2",
            "color=black, penwidth=1, dir=both, arrowtail=obox, taillabel=\"chosen\"",
        ),
        (
            "p3",
            "color=black, penwidth=1, dir=both, arrowtail=box, taillabel=\"chosen\"",
        ),
        (
            "p4",
            "color=black, penwidth=1, dir=both, arrowtail=box, taillabel=\"chosen\\n2\"",
        ),
        (
            "p5",
            "style=dashed, color=black, penwidth=1, taillabel=\"chosen\\n2\"",
        ),
    ] {
        assert_eq!(arc_attrs(&text, place), format!("{attrs}, {tooltip}"));
    }
    assert_eq!(text, dot(&net.snapshot().expect("a snapshot")));
}

/// The two heaviest of the tokens its filter accepts.
fn two<'a>(heavy: Candidates<'a, u32>) -> Option<(Vec<&'a u32>,)> {
    Some((heavy[..2].to_vec(),))
}

/// The oldest two nets.
fn two_nets<'a>(ships: Candidates<'a, Net>) -> Option<(Vec<&'a Net>,)> {
    Some((ships[..2].to_vec(),))
}

/// An arc that cancels what is reserved and that its binding function
/// decides writes `cancels reserved`, then `chosen`, then its number.
#[test]
fn chosen_is_below_cancels_reserved_where_the_arc_declares_both() {
    let mut b = NetBuilder::new();
    let sea = b.place_nested::<Net>("Sea");
    b.transition(
        "Scrap",
        (TakeArc::new(sea)
            .list_of(2)
            .cancels_reserved()
            .named("ships"),),
        (),
        |_: Vec<Lent<Net>>| (),
    )
    .binding_function(BindingFunction::function(
        "two_nets",
        ("ships",),
        ("ships",),
        two_nets,
    ));
    let net = b.build().expect("the net builds");
    assert_eq!(
        arc_attrs(&dot(&net), "p0"),
        format!(
            "color=black, penwidth=1, taillabel=\"cancels reserved\\nchosen\\n2\", \
             tooltip=\"{MARK}\""
        )
    );
}

/// An arc whose filter, or one it joins, asks for nothing in flight inside
/// writes those words below `cancels reserved` and `chosen` and above its
/// number, on a line dashed as any filter's; one with another filter writes
/// nothing of it.
#[test]
fn an_arc_that_waits_for_the_work_inside_says_so_below_the_other_marks() {
    let nothing = Filter::nothing_in_flight_inside;
    let mut b = NetBuilder::new();
    let sea = b.place_nested::<Net>("Sea");
    let dock = b.place_nested::<Net>("Dock");
    b.key(dock, "berth", |net: &Net| {
        net.count(petritype::PlaceId::new(0)) as i64
    });
    b.transition(
        "Scrap",
        (
            TakeArc::new(sea)
                .list_of(2)
                .cancels_reserved()
                .filter(nothing())
                .named("ships"),
            TakeArc::new(dock)
                .filter(Filter::all_of([Filter::equal("berth", 7), nothing()]))
                .named("tug"),
        ),
        (),
        |_: Vec<Lent<Net>>, _: Lent<Net>| (),
    )
    .binding_function(BindingFunction::function(
        "two_nets",
        ("ships",),
        ("ships",),
        two_nets,
    ));
    let plain = Filter::equal("berth", 7);
    b.transition(
        "Tow",
        (TakeArc::new(dock).filter(plain).named("tug"),),
        (),
        |_: Lent<Net>| (),
    );
    let net = b.build().expect("the net builds");
    let text = dot(&net);
    for line in [
        format!(
            "  p0 -> t0 [style=dashed, color=black, penwidth=1, taillabel=\"cancels \
             reserved\\nchosen\\nnothing in flight inside\\n2\", tooltip=\"{MARK}\"];\n"
        ),
        String::from(
            "  p1 -> t0 [style=dashed, color=black, penwidth=1, taillabel=\"nothing in flight \
             inside\"];\n",
        ),
        String::from("  p1 -> t1 [style=dashed, color=black, penwidth=1];\n"),
    ] {
        assert!(text.contains(&line), "{line}\n{text}");
    }
}

/// A highlight recolours a marked arc and keeps its mark, and a drawing
/// of a snapshot and a styled one carry the row and the mark too.
#[test]
fn every_drawing_carries_the_row_and_the_mark() {
    let mut net = loading(Some(designer_s("heaviest_two")), &Declared::default());
    let snapshot = net.snapshot().expect("a snapshot");
    assert_eq!(dot(&net), dot(&snapshot));
    net.record_events(true);
    net.fire(None).expect("Load fires");
    let last = net.drain_events().next().expect("the launch was logged");
    let lit = dot_with(
        &net,
        &Style {
            highlight: Highlight::from_event(&last),
            ..Style::default()
        },
    );
    assert_eq!(
        arc_attrs(&lit, "p0"),
        format!("color=magenta, penwidth=2, taillabel=\"chosen\\n2\", tooltip=\"{MARK}\"")
    );
    assert!(lit.contains(&format!("binding heaviest_two: {ROW}")));
}

/// Graphviz draws the row and the mark, and warns of nothing. Skipped
/// where Graphviz is not installed.
#[test]
fn graphviz_draws_the_row_and_the_mark() {
    use std::io::Write as _;
    use std::process::{Command, Stdio};

    let net = loading(
        Some(BindingFunction::as_much_as_fits("spare")),
        &Declared {
            limits: true,
            ..Declared::default()
        },
    );
    let Ok(mut child) = Command::new("dot")
        .arg("-Tsvg")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    else {
        return;
    };
    child
        .stdin
        .take()
        .expect("piped")
        .write_all(dot(&net).as_bytes())
        .expect("dot reads its input");
    let drawn = child.wait_with_output().expect("dot runs");
    let warned = String::from_utf8_lossy(&drawn.stderr);
    assert!(drawn.status.success() && warned.is_empty(), "{warned}");
    let svg = String::from_utf8_lossy(&drawn.stdout);
    assert!(svg.contains("binding spare as much as fits"), "{svg}");
    assert!(svg.contains(">chosen<"), "{svg}");
    assert!(svg.contains("&lt;low&gt;..3<"), "{svg}");
}
