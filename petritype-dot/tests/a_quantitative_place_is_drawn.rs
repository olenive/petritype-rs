//! The drawing of a quantitative place: a circle that fills as a level where
//! the place declares a capacity, and its number alone where it declares
//! none.

use petritype::{Net, NetBuilder};
use petritype_dot::{Style, dot, dot_with};

fn net(declare: impl FnOnce(&mut NetBuilder)) -> Net {
    let mut b = NetBuilder::new();
    declare(&mut b);
    b.build().expect("a net")
}

/// The statement of the node labelled `name`.
fn node(source: &str, name: &str) -> String {
    let label = format!("label=\"{name}\\n");
    let found = source.lines().find(|line| line.contains(&label));
    found.expect("the node").trim().to_owned()
}

fn water(b: &mut NetBuilder) -> petritype::QuantityRef<f64> {
    let water = b.quantitative_place("Water");
    b.seed_amount(water, 1.2);
    b.capacity(water, 2.0);
    b.minimum(water, 0.5);
    water
}

#[test]
fn it_is_a_circle_that_says_its_kind_its_limits_and_its_number() {
    let net = net(|b| {
        water(b);
        let escaped = b.quantitative_place("Escaped");
        b.seed_amount(escaped, 1e16);
        let account = b.quantitative_place("Account");
        b.seed_amount(account, -20);
        b.capacity(account, 0);
        b.minimum(account, -500);
        b.quantitative_place::<i64>("A \"tall\" one");
        let syrup = b.quantitative_place("Syrup");
        b.seed_amount(syrup, 0.7);
        b.tolerance(syrup, 0.000_001);
    });
    let source = dot(&net);
    assert_eq!(
        node(&source, "Water"),
        r#"p0 [shape=circle, style=filled, fillcolor="deepskyblue;0.467:white", gradientangle=90, color=black, penwidth=1, label="Water\nreal\ncapacity 2.0\nkeeps 0.5\n1.2"];"#
    );
    assert_eq!(
        node(&source, "Escaped"),
        r#"p1 [shape=circle, style=filled, fillcolor=white, color=black, penwidth=1, label="Escaped\nreal\n1e+16"];"#
    );
    assert_eq!(
        node(&source, "Account"),
        r#"p2 [shape=circle, style=filled, fillcolor="deepskyblue;0.96:white", gradientangle=90, color=black, penwidth=1, label="Account\nwhole\ncapacity 0\nkeeps -500\n-20"];"#
    );
    assert!(source.contains(r#"label="A \"tall\" one\nwhole\n0""#));
    assert!(source.contains(r#"label="Syrup\nreal\ntolerance 1e-06\n0.7""#));
}

#[test]
fn its_tolerance_is_a_line_after_what_it_keeps() {
    let net = net(|b| {
        let water = water(b);
        b.tolerance(water, 0.01);
    });
    assert!(
        dot(&net).contains(r#"label="Water\nreal\ncapacity 2.0\nkeeps 0.5\ntolerance 0.01\n1.2""#)
    );
    let style = Style {
        show_tokens: false,
        ..Style::default()
    };
    let without_tokens = dot_with(&net, &style);
    assert!(
        without_tokens.contains(r#"label="Water\nreal\ncapacity 2.0\nkeeps 0.5\ntolerance 0.01""#)
    );
}

#[test]
fn a_port_is_dotted_and_a_place_of_an_exposed_net_dashed() {
    let source = dot(&net(|b| {
        let water = water(b);
        b.port(water);
        b.exposed();
        b.quantitative_place::<i64>("Stock");
    }));
    assert!(node(&source, "Water").contains(r#"style="filled,dotted""#));
    assert!(node(&source, "Stock").contains(r#"style="filled,dashed""#));
}

#[test]
fn a_drawing_without_tokens_leaves_the_number_out() {
    let style = Style {
        show_tokens: false,
        ..Style::default()
    };
    let source = dot_with(
        &net(|b| {
            water(b);
        }),
        &style,
    );
    assert!(source.contains(r#"label="Water\nreal\ncapacity 2.0\nkeeps 0.5""#));
}

/// Its limits are its own net's drawing to show.
#[test]
fn a_port_s_cell_on_a_subnet_place_shows_its_kind_and_number() {
    let cellar = net(|b| {
        let keg = water(b);
        b.tolerance(keg, 0.01);
        b.port(keg);
        let orders = b.place::<String>("Orders");
        b.seed(orders, ["ale".to_owned()]);
        b.port(orders);
    });
    let source = dot(&net(|b| {
        b.subnet_place("Cellar", cellar);
    }));
    assert!(
        source.contains(r#"label="{Cellar|{<port0> Water\nreal\n1.2|<port1> Orders\n1}}""#),
        "{source}"
    );
}

#[test]
fn it_is_drawn_in_its_group_s_frame() {
    let source = dot(&net(|b| {
        let lab = b.group("Lab");
        let water = water(b);
        b.in_group(lab, water);
    }));
    let frame = source
        .split("subgraph cluster_0 {")
        .nth(1)
        .expect("a frame");
    assert!(frame.contains("shape=circle"), "{source}");
}

/// A port's cell included.
#[test]
fn a_snapshot_is_drawn_as_its_net_was() {
    let cellar = net(|b| {
        let keg = water(b);
        b.port(keg);
    });
    let mut net = net(|b| {
        water(b);
        b.subnet_place("Cellar", cellar);
        b.exposed();
    });
    let before = dot(&net);
    let taken = net.snapshot().expect("a snapshot");
    let water = net.place_named("Water").expect("the water");
    let command = petritype::Command::SetAmount {
        place: water,
        amount: petritype::AnyAmount::Real(0.75),
        net: None,
    };
    net.apply(command).expect("done");
    assert_ne!(dot(&net), before);
    assert_eq!(dot(&taken), before);
}
