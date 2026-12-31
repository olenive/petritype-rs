//! The drawing of completion criteria (`rules/nets-inside-nets.md` 25): what each
//! declares, a line at the place it names, a port's in its cell.

use petritype::{Filter, Net, NetBuilder, Parameter};
use petritype_dot::{Style, dot, dot_with};

fn net(declare: impl FnOnce(&mut NetBuilder)) -> Net {
    let mut b = NetBuilder::new();
    declare(&mut b);
    b.build().expect("a net")
}

/// The label of the node called `name`, its lines apart.
fn label(source: &str, name: &str) -> String {
    let begins = [format!("label=\"{name}"), format!("label=\"{{{name}|")];
    let found = source.lines().find_map(|line| {
        let at = begins.iter().find_map(|begin| line.find(begin))?;
        Some(line[at + "label=\"".len()..].trim_end_matches("\"];"))
    });
    found.expect("the node").replace("\\n", "\n")
}

#[test]
fn a_drawing_shows_each_criterion_at_its_place() {
    let trailer = net(|b| {
        let hold = b.place::<String>("Hold");
        b.port(hold);
        b.key(hold, "mark", String::clone);
        let fuel = b.quantitative_place::<f64>("Fuel");
        b.port(fuel);
    });
    let van = net(|b| {
        b.place::<String>("To deliver");
        let delivered = b.place::<String>("Delivered");
        b.key(delivered, "mark", String::clone);
        b.capacity(delivered, 9);
        b.seed(delivered, ["a book".to_owned()]);
        let returned = b.place::<String>("Returned");
        b.key(returned, "mark", String::clone);
        let trailer = b.subnet_place("Trailer", trailer);
        let hold = b.port_of::<String>(trailer, "Hold");
        let fuel = b.quantitative_port_of::<f64>(trailer, "Fuel");
        let tank = b.quantitative_place::<f64>("Tank");
        b.seed_amount(tank, 20.0);
        b.completion_criterion(delivered).at_least(4).at_most(9);
        b.completion_criterion(returned)
            .at_most(0)
            .filter(Filter::equal("mark", "lost"));
        b.completion_criterion(hold)
            .at_most(0)
            .filter(Filter::function("is lost", |mark: &String| mark == "lost"));
        b.completion_criterion(tank).at_least(10.0);
        b.completion_criterion(delivered)
            .at_most(1)
            .filter(Filter::equal("mark", "late"));
        b.completion_criterion(fuel).at_most(2.0);
    });
    let expected = [
        ("To deliver", "To deliver"),
        (
            "Delivered",
            "Delivered\ncapacity 9\ncompleted: at least 4, at most 9\ncompleted: at most 1 where \
             mark = \\\"late\\\"\n\\\"a book\\\"",
        ),
        (
            "Returned",
            "Returned\ncompleted: at most 0 where mark = \\\"lost\\\"",
        ),
        ("Tank", "Tank\nreal\ncompleted: at least 10.0\n20.0"),
        (
            "Trailer",
            "{Trailer|{<port0> Hold\ncompleted: at most 0 where is lost\n0|<port1> \
             Fuel\nreal\ncompleted: at most 2.0\n0.0}}",
        ),
    ];
    let copy = van.snapshot().expect("a copy");
    for source in [dot(&van), dot(&copy)] {
        for (name, says) in expected {
            assert_eq!(label(&source, name), says, "{source}");
        }
    }
    let style = Style {
        show_tokens: false,
        ..Style::default()
    };
    let hidden = dot_with(&van, &style);
    assert_eq!(
        label(&hidden, "Tank"),
        "Tank\nreal\ncompleted: at least 10.0",
        "a goal is no token"
    );
    let plain = net(|b| {
        b.place::<String>("Delivered");
    });
    assert!(!dot(&plain).contains("completed"));
}

#[test]
fn the_filter_of_a_criterion_is_written_as_a_reader_writes_one() {
    let above = Filter::greater_than("weight", 20.5);
    let filters = [
        (Filter::equal("mark", "a \"b\"\n"), r#"mark = "a \"b\"\n""#),
        (Filter::not_equal("whole", 3), "whole != 3"),
        (Filter::equal("flying", true), "flying = true"),
        (Filter::less_than("whole", 3), "whole < 3"),
        (Filter::at_most("whole", 3), "whole <= 3"),
        (above.clone(), "weight > 20.5"),
        (Filter::at_least("weight", 20), "weight >= 20"),
        (
            Filter::greater_than("weight", Parameter::named("limit")),
            "weight > $limit",
        ),
        (Filter::one_of("whole", [7, 9]), "whole in {7, 9}"),
        (Filter::absent("courier"), "courier absent"),
        (Filter::present("courier"), "courier present"),
        (
            Filter::all_of([
                above.clone(),
                Filter::all_of([above.clone(), Filter::present("courier")]),
            ]),
            "weight > 20.5 and (weight > 20.5 and courier present)",
        ),
    ];
    for (filter, says) in filters {
        let source = dot(&net(|b| {
            b.param("limit", 20.0);
            let shelf = b.place::<u32>("Shelf");
            b.key(shelf, "mark", |_: &u32| "x".to_owned());
            b.key(shelf, "whole", |_: &u32| 1_i64);
            b.key(shelf, "flying", |_: &u32| true);
            b.key(shelf, "weight", |_: &u32| 1.0);
            b.key(shelf, "courier", |_: &u32| Option::<i64>::None);
            b.completion_criterion(shelf)
                .at_most(0)
                .filter(filter.clone());
        }));
        let escaped = says.replace('\\', "\\\\").replace('"', "\\\"");
        let line = format!("completed: at most 0 where {escaped}\"];");
        assert!(source.contains(&line), "{line}\n{source}");
    }
}
