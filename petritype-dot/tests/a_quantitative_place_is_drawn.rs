//! The drawing of a quantitative place: a circle that fills as a level where
//! the place declares a capacity, and its number alone where it declares
//! none.

use petritype::{AmountArc, BindingFunction, Net, NetBuilder, Parameter};
use petritype_dot::{Highlight, Style, dot, dot_with};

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
        b.absolute_tolerance(syrup, 0.000_001);
        let plain = b.quantitative_place::<f64>("Plain");
        b.absolute_tolerance(plain, 0.0);
        b.relative_tolerance(plain, 1e-9);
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
    assert!(source.contains(r#"label="Syrup\nreal\nabsolute tolerance 1e-06\n0.7""#));
    assert!(
        source.contains(r#"label="Plain\nreal\n0.0""#),
        "each is drawn where it is other than its default"
    );
}

#[test]
fn each_tolerance_is_a_line_after_what_it_keeps() {
    let of = |absolute: f64, relative: f64| {
        net(|b| {
            let water = water(b);
            b.absolute_tolerance(water, absolute);
            b.relative_tolerance(water, relative);
        })
    };
    for (net, lines) in [
        (of(0.01, 1e-9), r"\nabsolute tolerance 0.01"),
        (of(0.0, 1e-6), r"\nrelative tolerance 1e-06"),
        (
            of(0.01, 1e-6),
            r"\nabsolute tolerance 0.01\nrelative tolerance 1e-06",
        ),
    ] {
        let label = |number: &str| {
            format!(r#"label="Water\nreal\ncapacity 2.0\nkeeps 0.5{lines}{number}""#)
        };
        assert!(dot(&net).contains(&label(r"\n1.2")), "{lines}");
        let style = Style {
            show_tokens: false,
            ..Style::default()
        };
        assert!(dot_with(&net, &style).contains(&label("")), "{lines}");
    }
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
        b.absolute_tolerance(keg, 0.01);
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

/// The statements of the arcs of a net whose `Pour` takes `$amount` and puts
/// it, at places of `$number`, drawn from the net and from a snapshot of it.
macro_rules! arcs_of {
    ($number:ty, $amount:expr) => {{
        let net = net(|b| {
            let vat = b.quantitative_place::<$number>("Vat");
            b.seed_amount(vat, 5 as $number);
            let tank = b.quantitative_place::<$number>("Tank");
            b.transition("Pour", (), (), || ())
                .amount_arc(tank.put($amount).named("mix"))
                .amount_arc(vat.take($amount).named("syrup"));
        });
        let arcs = |source: String| -> Vec<String> {
            let arcs = source.lines().filter(|line| line.contains("->"));
            arcs.map(|line| line.trim().to_owned()).collect()
        };
        let drawn = arcs(dot(&net));
        assert_eq!(drawn, arcs(dot(&net.snapshot().expect("a snapshot"))));
        drawn
    }};
}

/// A fixed amount is written at its arc's place end, as its place keeps it:
/// nothing for 1. The line is that of an arc of tokens.
#[test]
fn an_arc_that_moves_an_amount_has_it_at_its_place_end() {
    let labelled = |amount: &str| {
        vec![
            format!("t0 -> p1 [color=black, penwidth=1, headlabel=\"{amount}\"];"),
            format!("p0 -> t0 [color=black, penwidth=1, taillabel=\"{amount}\"];"),
        ]
    };
    let plain = vec![
        "t0 -> p1 [color=black, penwidth=1];".to_owned(),
        "p0 -> t0 [color=black, penwidth=1];".to_owned(),
    ];
    assert_eq!(arcs_of!(i64, 1), plain);
    assert_eq!(arcs_of!(i64, 2), labelled("2"));
    assert_eq!(arcs_of!(f64, 1.0), plain);
    assert_eq!(arcs_of!(f64, 2.0), labelled("2.0"));
    assert_eq!(arcs_of!(f64, 0.25), labelled("0.25"));
    assert_eq!(arcs_of!(f64, 1e-7), labelled("1e-07"));
}

/// The attributes of the arc of a net whose `Pour` leaves the amount it puts
/// into `Vat` to its function, drawn from the net and from a snapshot of it.
macro_rules! left {
    ($number:ty, .$($limit:ident($($value:expr)?)).+) => {{
        let net = net(|b| {
            let vat = b.quantitative_place::<$number>("Vat");
            b.param("few", 0.5);
            b.param("load", 2.0);
            let mix = vat.put_by_function().$($limit($($value)?)).+.named("mix");
            b.transition("Pour", (), (mix,), || (None::<$number>,));
        });
        let arc = |source: String| -> String {
            let arc = source.lines().find(|line| line.contains("->"));
            arc.expect("it is drawn").trim().to_owned()
        };
        let drawn = arc(dot(&net));
        assert_eq!(drawn, arc(dot(&net.snapshot().expect("a snapshot"))));
        let attrs = drawn.strip_prefix("t0 -> p0 [color=black, penwidth=1, headlabel=\"");
        attrs.expect("the line of an output arc").strip_suffix("\"];").unwrap().to_owned()
    }};
}

/// An arc that leaves its amount to the transition function has its least and
/// its most at the place, the least also where it declares none.
#[test]
fn an_arc_that_leaves_its_amount_to_the_function_has_its_limits_at_its_place_end() {
    assert_eq!(left!(i64, .at_most(2)), "0..2");
    assert_eq!(left!(i64, .at_most(1)), "0..1");
    assert_eq!(left!(i64, .at_least(1).at_most(1)), "1..1");
    assert_eq!(left!(i64, .at_most_any()), "0..any");
    assert_eq!(left!(i64, .at_least(1).at_most_any()), "1..any");
    assert_eq!(left!(f64, .at_most(2.0)), "0.0..2.0");
    assert_eq!(left!(f64, .at_least(0.25).at_most(1.5)), "0.25..1.5");
    assert_eq!(left!(f64, .at_least(1.0).at_most_any()), "1.0..any");
}

/// A limit read from a net parameter is written by the parameter's name.
#[test]
fn a_parameter_is_written_at_the_place_in_angle_brackets() {
    let (few, load) = (|| Parameter::named("few"), || Parameter::named("load"));
    assert_eq!(left!(f64, .at_most(load())), "0.0..<load>");
    assert_eq!(left!(f64, .at_least(few()).at_most(2.0)), "<few>..2.0");
    assert_eq!(
        left!(f64, .at_least(few()).at_most(load())),
        "<few>..<load>"
    );
    assert_eq!(left!(f64, .at_least(few()).at_most_any()), "<few>..any");
}

/// Limits that are checked again as a firing lands say so on a line above them.
#[test]
fn limits_checked_again_as_a_firing_lands_say_so_above_them() {
    let (few, load) = (|| Parameter::named("few"), || Parameter::named("load"));
    assert_eq!(
        left!(f64, .at_least(few()).at_most(load()).recheck_limits_when_landing()),
        "rechecked when landing\\n<few>..<load>"
    );
    assert_eq!(
        left!(f64, .at_least(few()).at_most_any().recheck_limits_when_landing()),
        "rechecked when landing\\n<few>..any"
    );
}

/// The box of a transition with no transition function names none, and nothing
/// its net sets for a function that fails.
#[test]
fn a_transition_with_no_function_is_drawn_with_nothing_of_one() {
    let source = dot(&net(|b| {
        let well = b.quantitative_place::<i64>("Well");
        b.transition_no_function("Pump")
            .amount_arc(well.take(1).named("water"))
            .waits_for_launch();
        b.transition("Drain", (), (), || ())
            .amount_arc(well.take(1).named("water"))
            .waits_for_launch();
        b.tries(3).switched_off_when_failed(true);
    }));
    let boxed = |name: &str| {
        let mut lines = source.lines();
        let line = lines.find(|line| line.contains(&format!("label=\"{name}")));
        line.expect("its box").to_owned()
    };
    let pump = boxed("Pump");
    assert!(
        pump.contains("label=\"Pump\\nwaits for launch\", tooltip="),
        "{pump}"
    );
    assert!(
        pump.contains(
            "waits for launch: a firing chosen is reserved, its amounts and tokens taken, and \
             lands once it is launched"
        ),
        "{pump}"
    );
    let drain = boxed("Drain");
    assert!(
        drain.contains("tries 3") && drain.contains("switched off when failed"),
        "{drain}"
    );
    assert!(drain.contains("and its transition function runs once it is launched"));
}

/// The statements of the arcs of a net whose `Look` has the arc `$arc` of
/// `Vat`, drawn from the net and from a snapshot of it.
macro_rules! drawn {
    ($number:ty, |$vat:ident| $arc:expr) => {{
        let net = net(|b| {
            let $vat = b.quantitative_place::<$number>("Vat");
            b.seed_amount($vat, 5 as $number);
            b.transition("Look", (), (), || ())
                .amount_arc($arc.named("gauge"));
        });
        let arc = |source: String| -> String {
            let arc = source.lines().find(|line| line.contains("->"));
            arc.expect("it is drawn").trim().to_owned()
        };
        let drawn = arc(dot(&net));
        assert_eq!(drawn, arc(dot(&net.snapshot().expect("a snapshot"))));
        let attrs = drawn.strip_prefix("p0 -> t0 [").expect("an input arc");
        attrs.strip_suffix("];").expect("attributes").to_owned()
    }};
}

/// An arc that reads an amount and one that is inhibited by one have the line
/// of such an arc of tokens, with the amount at the place where it is not 1.
#[test]
fn an_arc_that_reads_or_is_inhibited_by_an_amount_has_it_at_its_place_end() {
    let reads = "style=dotted, color=dimgray, arrowhead=normal, penwidth=1";
    let inhibits = "style=dotted, color=dimgray, arrowhead=odot, penwidth=1";
    let labelled = |line: &str, amount: &str| format!("{line}, taillabel=\"{amount}\"");
    assert_eq!(drawn!(i64, |vat| vat.read(1)), reads);
    assert_eq!(drawn!(i64, |vat| vat.read(5)), labelled(reads, "5"));
    assert_eq!(drawn!(f64, |vat| vat.read(5.0)), labelled(reads, "5.0"));
    assert_eq!(drawn!(f64, |vat| vat.read(1.0)), reads);
    assert_eq!(drawn!(i64, |vat| vat.inhibit_from(1)), inhibits);
    assert_eq!(
        drawn!(f64, |vat| vat.inhibit_from(1.5)),
        labelled(inhibits, "1.5")
    );
}

/// A survey is a square at the place, hollow, or filled with its least beside
/// it, whatever that is.
#[test]
fn an_arc_that_surveys_an_amount_is_a_square_at_its_place() {
    let survey = "style=dotted, color=dimgray, arrowhead=normal, penwidth=1, dir=both";
    let least = |shown: &str| format!("{survey}, arrowtail=box, taillabel=\"{shown}\"");
    assert_eq!(
        drawn!(i64, |vat| vat.survey()),
        format!("{survey}, arrowtail=obox")
    );
    assert_eq!(drawn!(i64, |vat| vat.survey().at_least(0)), least("0"));
    assert_eq!(drawn!(i64, |vat| vat.survey().at_least(1)), least("1"));
    assert_eq!(drawn!(f64, |vat| vat.survey().at_least(2.0)), least("2.0"));
}

/// Arcs that take, read and survey at one place have their names written; an
/// inhibitor arc is neither counted nor named.
#[test]
fn arcs_that_take_read_and_survey_at_one_place_are_named_and_an_inhibitor_arc_is_not() {
    let source = |several: bool| {
        dot(&net(|b| {
            let vat = b.quantitative_place::<i64>("Vat");
            b.seed_amount(vat, 5);
            let mut taste = b.transition("Taste", (), (), || ());
            taste
                .amount_arc(vat.take(2).named("taken"))
                .amount_arc(vat.inhibit_from(9).named("full"));
            if several {
                taste
                    .amount_arc(vat.read(3).named("gauge"))
                    .amount_arc(vat.survey().named("rest"));
            }
        }))
    };
    let named = source(true);
    for name in ["taken", "gauge", "rest"] {
        assert!(named.contains(&format!("label=\"{name}\"")), "{named}");
    }
    assert!(!named.contains("full"), "{named}");
    let alone = source(false);
    assert!(
        !alone.contains("taken") && !alone.contains("full"),
        "{alone}"
    );
}

/// Two arcs of one transition that go each way at one place are not named; and
/// each is lit with its ends.
#[test]
fn an_arc_of_an_amount_alone_in_its_direction_is_not_named_and_is_lit_with_its_ends() {
    let net = net(|b| {
        let mix = b.quantitative_place::<i64>("Mix");
        b.transition("Stir", (), (), || ())
            .amount_arc(mix.take(2).named("old"))
            .amount_arc(mix.put(3).named("new"));
    });
    let (stir, _) = net.transitions().next().expect("Stir");
    let lit = |places: Vec<_>| {
        let style = Style {
            highlight: Some(Highlight {
                transition: stir,
                places,
                failed: false,
            }),
            ..Style::default()
        };
        dot_with(&net, &style)
    };
    let (mix, _) = net.places().next().expect("Mix");
    let source = lit(vec![mix]);
    assert_eq!(
        (
            source
                .matches("color=magenta, penwidth=2, taillabel=\"2\"")
                .count(),
            source
                .matches("color=magenta, penwidth=2, headlabel=\"3\"")
                .count()
        ),
        (1, 1),
        "{source}"
    );
    assert!(
        !source.contains("old") && !source.contains("new"),
        "{source}"
    );
    assert!(lit(Vec::new()).contains("color=black, penwidth=1, taillabel=\"2\""));
}

/// What an event of a firing lights has the places of its amounts beside
/// those of its tokens: taken by a launch, put by a landing, given back by a
/// failure.
#[test]
fn an_event_lights_the_places_its_firing_moved_an_amount_at() {
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<i64>("Vat");
    b.seed_amount(vat, 1);
    let tank = b.quantitative_place::<i64>("Tank");
    let calls = std::sync::atomic::AtomicU32::new(0);
    let pour = b
        .transition("Pour", (), (), move || {
            if calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                return Err(std::io::Error::other("the pump is blocked"));
            }
            Ok(())
        })
        .amount_arc(vat.take(1).named("syrup"))
        .amount_arc(tank.put(1).named("mix"))
        .inline()
        .id();
    let mut net = b.build().expect("a net");
    net.record_events(true);
    for _ in 0..2 {
        net.fire(pour).expect("it can launch");
    }
    let lit: Vec<_> = net
        .drain_events()
        .map(|event| Highlight::from_event(&event).expect("a firing's").places)
        .collect();
    assert_eq!(lit, [[vat.id()], [vat.id()], [vat.id()], [tank.id()]]);
}

/// A launch lights what its firing reads too, as it does of tokens; what ends
/// lights what it put or gave back.
#[test]
fn a_launch_lights_the_places_its_firing_reads_an_amount_at() {
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<i64>("Vat");
    b.seed_amount(vat, 6);
    let keg = b.quantitative_place::<i64>("Keg");
    let look = b
        .transition("Look", (), (), || ())
        .amount_arc(vat.read(5).named("gauge"))
        .amount_arc(keg.survey().named("rest"))
        .inline()
        .id();
    let mut net = b.build().expect("a net");
    net.record_events(true);
    net.fire(look).expect("it can launch");
    let lit: Vec<_> = net
        .drain_events()
        .map(|event| Highlight::from_event(&event).expect("a firing's").places)
        .collect();
    assert_eq!(lit, [vec![vat.id()], vec![]]);
}

/// What is written at the place end of the two arcs of `Draw`, which moves the
/// amount `x`, which a binding function gives, from `Vat` into `Tank`.
macro_rules! named {
    ($number:ty, [$($take:tt)*], [$($put:tt)*]) => {{
        let net = net(|b| {
            let vat = b.quantitative_place::<$number>("Vat");
            let tank = b.quantitative_place::<$number>("Tank");
            b.param("few", 1 as $number);
            b.param("load", 3 as $number);
            let gives = |_: &AmountArc<$number>| Some((1 as $number,));
            b.transition_no_function("Draw")
                .amount_arc(vat.take_named("x")$($take)*.named("vat"))
                .amount_arc(tank.put_named("x")$($put)*.named("tank"))
                .binding_function(BindingFunction::function("ask", ("vat",), ("x",), gives));
        });
        let arcs = |source: String| -> Vec<String> {
            let arcs = source.lines().filter(|line| line.contains("->"));
            arcs.map(|line| line.trim().to_owned()).collect()
        };
        let drawn = arcs(dot(&net));
        assert_eq!(drawn, arcs(dot(&net.snapshot().expect("a snapshot"))));
        let [take, put] = &drawn[..] else { panic!("{drawn:?}") };
        let words = |line: &str, before: &str| {
            let words = line.strip_prefix(before).expect("the line of the arc");
            words.strip_suffix("\"];").unwrap().to_owned()
        };
        (
            words(take, "p0 -> t0 [color=black, penwidth=1, taillabel=\""),
            words(put, "t0 -> p1 [color=black, penwidth=1, headlabel=\""),
        )
    }};
}

#[test]
fn the_name_and_the_limits_are_drawn_at_the_arc() {
    let two = |take: &str, put: &str| (take.to_owned(), put.to_owned());
    assert_eq!(named!(i64, [], []), two("x", "x"));
    assert_eq!(
        named!(i64, [.at_most(5)], [.at_least(2)]),
        two("x 0..5", "x 2..any")
    );
    let few = || Parameter::named("few");
    let load = || Parameter::named("load");
    assert_eq!(
        named!(i64, [.at_least(few()).at_most(load())], [.at_most(4)]),
        two("x <few>..<load>", "x 0..4")
    );
    assert_eq!(
        named!(f64, [.at_most(5.0)], [.at_least(few())]),
        two("x 0.0..5.0", "x <few>..any")
    );
    // A least of 0 is none.
    assert_eq!(named!(i64, [.at_least(0)], []), two("x", "x"));
}

#[test]
fn a_named_amount_is_marked_by_its_name_and_not_as_chosen() {
    let net = net(|b| {
        let vat = b.quantitative_place::<i64>("Vat");
        let gives = |_: &AmountArc<i64>| Some((1_i64,));
        b.transition_no_function("Draw")
            .amount_arc(vat.take_named("x").at_most(5).named("vat"))
            .binding_function(BindingFunction::cut_to_limits(
                "wish",
                ("vat",),
                ("x",),
                gives,
            ));
    });
    let source = dot(&net);
    assert!(source.contains("binding wish cut to limits"), "{source}");
    assert!(source.contains("x 0..5"), "{source}");
    let arc = source.lines().find(|line| line.contains("->")).unwrap();
    assert!(!arc.contains("chosen"), "{arc}");
}

/// An arc of the net around at a quantitative port draws its amount and ends at
/// the port's cell, as an arc of tokens does.
#[test]
fn an_arc_at_a_port_of_a_net_inside_draws_its_amount_and_ends_at_the_port_s_cell() {
    let mut b = NetBuilder::new();
    let keg = b.quantitative_place::<f64>("Keg");
    b.seed_amount(keg, 5.0);
    b.capacity(keg, 8.0);
    b.port(keg);
    let cellar = b.build().expect("a cellar");
    let mut b = NetBuilder::new();
    let cellar = b.subnet_place("Cellar", cellar);
    let keg = b.quantitative_port_of::<f64>(cellar, "Keg");
    let back = keg.put_by_function().at_most(2.0).named("back");
    b.transition("Serve", (), (back,), || (1.0_f64,))
        .amount_arc(keg.take(3.0).named("beer"))
        .amount_arc(keg.survey().at_least(2.0).named("rest"));
    let net = b.build().expect("a tavern");
    let text = dot(&net);
    let of = |start: &str| -> Vec<&str> {
        let lines = text.lines().map(str::trim_start);
        lines.filter(|line| line.starts_with(start)).collect()
    };
    let hands = of("p0 -> t0 ");
    assert_eq!(hands.len(), 2, "{text}");
    assert!(hands[0].contains("taillabel=\"3.0\""), "{text}");
    assert!(hands[1].contains("taillabel=\"2.0\""), "{text}");
    assert!(
        hands.iter().all(|arc| arc.contains("tailport=port0")),
        "{text}"
    );
    let puts = of("t0 -> p0 ");
    assert_eq!(puts.len(), 1, "{text}");
    assert!(puts[0].contains("headlabel=\"0.0..2.0\""), "{text}");
    assert!(puts[0].contains("headport=port0"), "{text}");
    assert_eq!(text, dot(&net.snapshot().expect("a snapshot")));
}
