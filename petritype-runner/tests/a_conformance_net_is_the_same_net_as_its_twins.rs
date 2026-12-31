//! What a conformance net is beside its topology, which no shared transcript
//! shows, is what its Python and TypeScript twins declare.

use petritype::{Launch, Net, Outcome, Params, Templates};
use serde_json::{Value, json};

use crate::nets;

/// The first net in the place of nets `place` of `net`.
fn first<'a>(net: &'a Net, place: &str) -> &'a Net {
    let place = net.place_ref::<Net>(place).expect("a place of nets").id();
    let (token, _) = net.tokens(place).next().expect("a net there");
    net.token::<Net>(place, token).expect("a net")
}

/// `Helpers` of a team takes a team as well as a worker.
#[test]
fn a_team_s_own_places_know_the_template_team() {
    let turns = nets::turns::turns(&Params::new()).expect("it builds");
    let team = first(&turns, "Crew");
    for saved in [team, first(team, "Helpers")] {
        let saved = saved.to_json().expect("it saves");
        let restored = team
            .templates()
            .restore(saved.clone())
            .expect("it is known");
        assert_eq!(restored.to_json().expect("it saves"), saved);
    }
}

/// The tokens at `place`, as the marking writes them.
fn held(net: &Net, place: &str) -> Vec<Value> {
    let marking = net.export_marking().expect("it saves");
    marking.get(place).expect("a place of the net").to_vec()
}

/// `net` keeps `token` at `place` as its JSON gives it, by a load and an
/// export of the marking.
#[track_caller]
fn keeps(mut net: Net, place: &str, token: Value) {
    let mut marking = net.export_marking().expect("it saves");
    marking.insert(place.to_owned(), vec![token.clone()]);
    net.import_marking(&marking)
        .unwrap_or_else(|refused| panic!("{token} at {place:?}: {refused}"));
    assert_eq!(held(&net, place), [token]);
}

/// A net of `templates` built with these parameters.
fn built(templates: &Templates, name: &str, params: Value) -> Net {
    let params = serde_json::from_value(params).expect("an object");
    templates.build(name, &params).expect("it builds")
}

/// A whole number is of 64 bits with a sign in every net, a count, an
/// amount and a number of an order included.
#[test]
fn a_whole_number_may_be_below_zero_or_beyond_32_bits() {
    let none = Params::new();
    let (turns, levels) = (nets::turns::templates(), nets::levels_net::templates());
    for n in [i64::MIN, -1, 1 << 32, i64::MAX] {
        keeps(
            nets::parcel_distribution(&none).unwrap(),
            "Receiving",
            json!({"id": n, "deferrals": n}),
        );
        keeps(
            nets::wildlife(&none).unwrap(),
            "Forest",
            json!({"name": "Fox", "class": "Mammal", "diet": "Omnivore",
                   "population": n, "destination": null}),
        );
        let order = json!({"number": n, "basket": "Teapot", "subtotal": n, "shipping": n});
        let saving = json!({"order": n, "promotion": "Sale", "amount": n});
        let promotion = json!({"name": "Sale", "percent_off": n, "amount_off": n,
                               "minimum": n, "free_shipping": false});
        let receipt = json!({"order": order, "savings": [saving], "total": n});
        for (place, token) in [
            ("Orders", order),
            ("Promotions", promotion),
            ("Savings", saving),
            ("Priced", receipt),
        ] {
            keeps(nets::shop(&none).unwrap(), place, token);
        }
        for place in ["Inbox", "Outbox"] {
            keeps(nets::turns::turns(&none).unwrap(), place, json!(n));
        }
        for (template, place) in [
            ("Worker", "Todo"),
            ("Worker", "Done"),
            ("Team", "Todo"),
            ("Team", "Done"),
        ] {
            keeps(built(&turns, template, json!({})), place, json!(n));
        }
        let hero = json!({"name": "Ada", "xp": n, "fought": false});
        keeps(nets::levels(&none).unwrap(), "Door", hero.clone());
        let level = built(&levels, "Level", json!({ "reward": n }));
        assert_eq!(level.to_json().unwrap()["params"], json!({ "reward": n }));
        keeps(level, "Lobby", hero);
    }
}

/// A cabin's seats and its capacity, and the threshold of `wildlife`, too.
#[test]
fn a_parameter_that_is_a_whole_number_may_be_below_zero_or_beyond_32_bits() {
    let cabins = nets::transit_net::templates();
    for n in [i64::MIN, -1, 1 << 32, i64::MAX] {
        for (template, params) in [
            ("Cabin", json!({"seats": n, "capacity": n})),
            ("Deck", json!({"capacity": n})),
            ("Pod", json!({"seats": n, "capacity": n})),
        ] {
            let saved = built(&cabins, template, params.clone()).to_json().unwrap();
            assert_eq!(saved["params"], params, "{template}");
            cabins.restore(saved).expect("it is restored");
        }
        let mut wildlife = nets::wildlife(&Params::new()).unwrap();
        wildlife
            .set_param("spread_threshold", n)
            .expect("it is set");
    }
}

/// Fires the one transition of `net` that can and answers the tokens then at `place`.
fn fired(mut net: Net, marking: Value, transition: &str, place: &str) -> Vec<Value> {
    net.import_marking(&serde_json::from_value(marking).expect("a marking"))
        .expect("it loads");
    let transition = net.transition_named(transition).expect("a transition");
    let firing = net.fire_with(transition, Launch::WAIT).unwrap().unwrap();
    assert!(firing.outcome().is_some_and(Outcome::landed), "{firing:?}");
    held(&net, place)
}

/// Whole numbers divide rounding down, below zero too, as Python's do, and
/// a receipt's total is held at zero and at the largest there is.
#[test]
fn the_shop_reckons_below_zero_and_at_the_largest_amount() {
    let total = |subtotal: i64, shipping: i64, percent_off: i64, amount_off: i64| {
        let marking = json!({
            "Orders": [{"number": 1, "basket": "Tea", "subtotal": subtotal, "shipping": shipping}],
            "Promotions": [{"name": "Sale", "percent_off": percent_off,
                            "amount_off": amount_off, "minimum": i64::MIN}],
        });
        let shop = nets::shop(&Params::new()).unwrap();
        fired(shop, marking, "Price Order", "Priced")[0].clone()
    };
    // -150 / 100, rounded down, is -2.
    let receipt = total(-150, 450, 1, 5);
    assert_eq!(receipt["savings"][0]["amount"], 3);
    assert_eq!(receipt["total"], 297);
    assert_eq!(total(-150, 0, 0, 0)["total"], 0);
    assert_eq!(total(i64::MAX, i64::MAX, 0, 0)["total"], i64::MAX);
}

/// `Spread` halves rounding down, and `crowding` compares with ten times
/// any threshold.
#[test]
fn species_spread_below_zero() {
    let spread = |population: i64, threshold: i64| {
        let mut net = nets::wildlife(&Params::new()).unwrap();
        net.set_param("spread_threshold", threshold).unwrap();
        let egret = json!({"name": "Egret", "class": "Bird", "diet": "Insectivore",
                           "population": population});
        let marking = json!({ "Savanna": [egret] });
        fired(net, marking, "Spread Savanna Wetland", "Savanna")[0]["population"].clone()
    };
    assert_eq!(spread(-3, -10), -2);
    assert_eq!(spread(i64::MAX, i64::MAX - 1), i64::MAX / 2);
}

/// With no seat, or fewer, a passenger stands; with no room, nobody boards.
#[test]
fn a_cabin_with_fewer_than_no_seats_seats_nobody() {
    let cabins = nets::transit_net::templates();
    let mut cabin = built(&cabins, "Cabin", json!({"seats": -1, "capacity": -1}));
    let door = cabin.place_ref::<String>("Door").expect("the door");
    cabin.put(door, "Ada".to_owned());
    let named = |name: &str| cabin.transition_named(name).unwrap();
    assert_eq!(cabin.enabled(), [named("Stand")]);
}

/// The gate that `Remove radio` waits at is the yard's: a car built by its
/// template stands at none, and its radio comes out at once.
#[test]
fn a_car_built_by_its_template_stands_at_no_gate() {
    let car = built(&nets::scrapyard::templates(), "Car", json!({}));
    assert!(fired(car, json!({"Radio": ["radio"]}), "Remove radio", "Radio").is_empty());
}

/// The templates that the places of each net with nets inside it know
/// (`dev-docs/EXAMPLE_COVERAGE.md`, 1.10). The last four hold a net stamped
/// with the name of a template that they do not register. `levels` is not
/// here: its template is in a registry beside the net, which no place of
/// the world restores from.
#[test]
fn a_net_registers_the_templates_its_twins_register() {
    let steps = nets::executor::Pool::new(1).steps();
    let none = Params::new();
    let city = nets::transit_net::build_city()
        .expect("the city builds")
        .net;
    for (net, expected) in [
        (Ok(city), &["Cabin", "Deck", "Pod"][..]),
        (nets::turns::turns(&none), &["Team", "Worker"]),
        (nets::harbour::harbour(&none), &["Hold", "Ship"]),
        (nets::roll_call::roll_call(&none), &["Squad"]),
        (nets::trays::trays(&none), &["Unit"]),
        (
            nets::post_office::post_office(&none),
            &["Exposed Post", "Post"],
        ),
        (nets::kiln::kiln(&none), &["crate"]),
        (nets::scrapyard::scrapyard(&none), &["Car"]),
        (nets::groups::groups(&none), &[]),
        (nets::workshop::workshop(&none, &steps), &[]),
        (nets::cellar::cellar(&none), &[]),
        (nets::odd_names::odd_names(&none), &[]),
    ] {
        let net = net.unwrap_or_else(|error| panic!("{expected:?}: {error}"));
        assert_eq!(net.templates().names().collect::<Vec<_>>(), expected);
    }
}
