//! Copying, saving and loading a net with a quantitative place are not built
//! yet, and each says so, naming the place, rather than leave the place's
//! number out: also where it is in a subnet, or in a net a token carries.

use petritype::{Net, NetBuilder};

fn cellar(b: &mut NetBuilder) {
    let keg = b.quantitative_place("Keg");
    b.seed_amount(keg, 1.5);
    let till = b.quantitative_place("Till");
    b.seed_amount(till, 20);
}

fn words(act: &str, places: &str) -> String {
    format!(
        "{act} is not built yet for a net with a quantitative place, whose number would be left \
         out: this one has {places}"
    )
}

const OWN: &str = "\"Keg\", \"Till\"";

fn around(name: &str, net: Net) -> Net {
    let mut b = NetBuilder::new();
    b.subnet_place(name, net);
    b.build().expect("a net around")
}

fn plain() -> Net {
    let mut b = NetBuilder::new();
    cellar(&mut b);
    b.build().expect("a cellar")
}

#[test]
fn a_snapshot_is_refused_naming_each_place_by_its_way_there() {
    let said = |net: Net| net.snapshot().expect_err("not built").to_string();
    assert_eq!(said(plain()), words("copying", OWN));
    let tavern = around("Cellar", plain());
    assert_eq!(said(around("Tavern", tavern)), {
        let deep = "of subnet place \"Cellar\" of subnet place \"Tavern\"";
        words("copying", &format!("\"Keg\" {deep}, \"Till\" {deep}"))
    });
}

#[test]
fn a_net_without_one_is_copied_as_ever() {
    let mut b = NetBuilder::new();
    let orders = b.place::<String>("Orders");
    b.seed(orders, ["ale".to_owned()]);
    let copy = b.build().expect("a net").snapshot().expect("a copy");
    assert_eq!(copy.count(orders.id()), 1);
}

#[cfg(feature = "serde")]
mod saved {
    use petritype::serde_json::{Value, json};
    use petritype::{Marking, Params, Templates};

    use super::*;

    fn templates() -> Templates {
        let mut templates = Templates::new();
        templates.register("a cellar with a keg", |_: &Params| {
            let mut b = NetBuilder::new();
            let orders = b.place::<String>("Orders");
            b.serializable(orders);
            b.seed(orders, ["ale".to_owned()]);
            cellar(&mut b);
            b.build()
        });
        let cellars = templates.clone();
        templates.register("a tavern", move |params: &Params| {
            let mut b = NetBuilder::new();
            b.subnet_place("Cellar", cellars.build("a cellar with a keg", params)?);
            Ok::<_, Box<dyn std::error::Error + Send + Sync>>(b.build()?)
        });
        templates
    }

    fn form() -> Value {
        json!({
            "template": "a cellar with a keg",
            "marking": {"Orders": ["ale"]},
            "params": {},
            "switched_on": {},
        })
    }

    const INSIDE: &str = "\"Keg\" of subnet place \"Cellar\", \"Till\" of subnet place \"Cellar\"";

    type Act = fn(&mut Net) -> String;

    const ACTS: [(&str, Act); 6] = [
        ("saving", |net| net.to_json().expect_err("save").to_string()),
        ("saving the marking", |net| {
            net.export_marking().expect_err("export").to_string()
        }),
        ("loading a marking", |net| {
            let refused = net.import_marking(&Marking::new());
            refused.expect_err("import").to_string()
        }),
        ("copying", |net| {
            net.duplicate().expect_err("duplicate").to_string()
        }),
        ("copying", |net| {
            net.snapshot().expect_err("snapshot").to_string()
        }),
        ("saving", |net| {
            petritype::serde_json::to_string(&*net)
                .expect_err("save")
                .to_string()
        }),
    ];

    #[test]
    fn each_act_on_the_whole_net_is_refused_and_changes_nothing() {
        for (template, places) in [("a cellar with a keg", OWN), ("a tavern", INSIDE)] {
            for (said, act) in ACTS {
                let mut net = templates().build(template, &Params::new()).expect("a net");
                net.record_events(true);
                assert_eq!(act(&mut net), words(said, places));
                assert_eq!(net.drain_events().count(), 0);
                if let Some(orders) = net.place_named("Orders") {
                    assert_eq!(net.count(orders), 1);
                }
            }
        }
    }

    #[test]
    fn a_restore_of_a_form_whose_template_has_one_is_refused() {
        let refused = templates().restore(form()).expect_err("not built");
        assert!(
            refused
                .to_string()
                .ends_with(&words("loading a saved form", OWN)),
            "{refused}"
        );
    }

    #[test]
    fn a_net_a_token_carries_is_refused_with_the_net_that_holds_it() {
        let mut b = NetBuilder::new();
        let cellars = b.place_nested::<Net>("Cellars");
        b.serializable(cellars);
        b.templates(&templates());
        let inner = templates().build("a cellar with a keg", &Params::new());
        b.seed(cellars, [inner.expect("a cellar")]);
        let carrier = b.build().expect("a carrier");
        for (said, refused) in [
            ("saving", carrier.export_marking().unwrap_err().to_string()),
            ("copying", carrier.snapshot().unwrap_err().to_string()),
        ] {
            assert!(refused.contains(&words(said, OWN)), "{refused}");
        }
    }
}
