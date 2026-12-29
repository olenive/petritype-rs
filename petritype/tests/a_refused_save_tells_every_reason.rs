//! A refused save tells every reason that holds, the first leading and the
//! others as `also`, as a refused load does (`rules/from-outside.md` 2, 10):
//! in the order of the places and of their tokens, a subnet's within its
//! place's. So of a marking exported, a save and a duplicate, at every
//! depth. The words name three reasons of each kind, wherever they are met,
//! and how many more.
#![cfg(feature = "serde")]

use petritype::{BuildError, Net, NetBuilder, NetError, Params, Templates};

const NO_TEMPLATE: &str = "the net was not built from a template, so it cannot be rebuilt";

/// A token that carries a net.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct Bus {
    cabin: Net,
}

impl petritype::Nested for Bus {
    fn nets(&self) -> Vec<(&str, &Net)> {
        vec![("cabin", &self.cabin)]
    }
    fn nets_mut(&mut self) -> Vec<(&str, &mut Net)> {
        vec![("cabin", &mut self.cabin)]
    }
    fn duplicate(&self) -> Result<Self, NetError> {
        Ok(Bus {
            cabin: self.cabin.duplicate()?,
        })
    }
}

/// A token of a place of speeds, of which one below 0 has no JSON form.
#[derive(Debug, Clone, serde::Deserialize)]
struct Speed(f64);

/// One no save writes.
const UNWRITTEN: Speed = Speed(-1.0);

impl serde::Serialize for Speed {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self.0 < 0.0 {
            true => Err(serde::ser::Error::custom(
                "a speed below 0 is not written down",
            )),
            false => serializer.serialize_f64(self.0),
        }
    }
}

/// `Seats`, holding `seats`.
fn seated(seats: impl IntoIterator<Item = Speed>) -> Result<Net, BuildError> {
    let mut b = NetBuilder::new();
    let place = b.place::<Speed>("Seats");
    b.serializable(place);
    b.seed(place, seats);
    b.build()
}

/// [`seated`], which no template built.
fn cabin(seats: impl IntoIterator<Item = Speed>) -> Net {
    seated(seats).unwrap()
}

/// `Depot`, holding a bus for each of `cabins`.
fn depot(cabins: impl IntoIterator<Item = Net>) -> NetBuilder {
    let mut b = NetBuilder::new();
    let place = b.place_nested::<Bus>("Depot");
    b.serializable(place);
    b.seed(place, cabins.into_iter().map(|cabin| Bus { cabin }));
    b
}

/// `Cabin`; `Depot`, whose one bus has a cabin no template built; and
/// `World`, with everything a save is refused for: two such buses beside one
/// a template built, a subnet that cannot be saved for its own token, one
/// that no template built, a place not marked and a token that will not
/// serialise.
fn templates() -> Templates {
    let mut templates = Templates::new();
    templates.register("Cabin", |_: &Params| seated([Speed(1.0)]));
    templates.register("Depot", |_: &Params| depot([cabin([Speed(1.0)])]).build());
    let inner = templates.clone();
    templates.register("World", move |_: &Params| {
        let build = |name| inner.build(name, &Params::new()).expect("it builds");
        let mut b = depot([cabin([Speed(1.0)]), build("Cabin"), cabin([Speed(2.0)])]);
        b.subnet_place("Yard", build("Depot"));
        b.place::<u32>("Plain");
        b.subnet_place("Shed", cabin([UNWRITTEN]));
        let speeds = b.place::<Speed>("Speed");
        b.serializable(speeds);
        b.seed(speeds, [UNWRITTEN, Speed(3.0)]);
        b.build()
    });
    templates
}

/// Each reason `error` tells, itself first, as its kind and its place.
fn reasons(error: &NetError) -> Vec<String> {
    error
        .reasons()
        .map(|reason| match reason {
            NetError::CannotSerialize { name, token, .. } => format!("token {token} of {name}"),
            NetError::NotSerializable { name, .. } => format!("not marked {name}"),
            NetError::CannotSaveSubnet { name, source, .. } => {
                let source = source.downcast_ref::<NetError>().expect("a NetError");
                match source {
                    NetError::NoTemplate => format!("no template {name}"),
                    source => format!("{name}: {}", reasons(source).join(", ")),
                }
            }
            other => panic!("no reason of a save: {other:?}"),
        })
        .collect()
}

#[test]
fn a_refused_save_tells_every_reason() {
    let net = templates().build("World", &Params::new()).unwrap();
    let export = net.export_marking().expect_err("it cannot be saved");
    let told = [
        "token 0 of Depot",
        "token 2 of Depot",
        "Yard: token 0 of Depot",
        "not marked Plain",
        "no template Shed",
        "token 3 of Speed",
    ];
    assert_eq!(reasons(&export), told);
    let said = export.to_string();
    // Of the four tokens, one of them the yard's, the words name three.
    assert_eq!(
        said,
        format!(
            "place \"Depot\" (PlaceId(0)): token TokenId(0) cannot be serialised: {NO_TEMPLATE}; \
             also, place \"Depot\" (PlaceId(0)): token TokenId(2) cannot be serialised: \
             {NO_TEMPLATE}; also, place \"Yard\" (PlaceId(1)) holds a subnet that cannot be \
             saved: place \"Depot\" (PlaceId(0)): token TokenId(0) cannot be serialised: \
             {NO_TEMPLATE}, and 1 more; also, place \"Plain\" (PlaceId(2)) is not marked serializable; also, \
             place \"Shed\" (PlaceId(3)) holds a subnet that cannot be saved: {NO_TEMPLATE}"
        )
    );
    // A copy needs no template: it is refused for the rest alone.
    let duplicate = net.duplicate().expect_err("nor duplicated");
    assert_eq!(
        reasons(&duplicate),
        [
            "not marked Plain",
            "Shed: token 0 of Seats",
            "token 3 of Speed"
        ]
    );
    let save = serde_json::to_value(&net).expect_err("nor saved");
    assert_eq!(save.to_string(), said);
}

/// The subnet's own reasons are told within its place's, and of one kind the
/// words say the first three and how many more, while the fields hold all.
#[test]
fn a_subnet_s_reasons_are_told_together_and_the_words_name_three() {
    let mut templates = Templates::new();
    templates.register("Depot", |_: &Params| {
        depot((0..5).map(|n| cabin([Speed(f64::from(n))]))).build()
    });
    let mut b = NetBuilder::new();
    b.subnet_place("Yard", templates.build("Depot", &Params::new()).unwrap());
    let error = b.build().unwrap().export_marking().unwrap_err();
    let tokens: Vec<String> = (0..5).map(|n| format!("token {n} of Depot")).collect();
    assert_eq!(reasons(&error), [format!("Yard: {}", tokens.join(", "))]);
    let said = error.to_string();
    assert_eq!(said.matches(NO_TEMPLATE).count(), 3, "{said}");
    assert!(
        said.ends_with(&format!("{NO_TEMPLATE}, and 2 more")),
        "{said}"
    );
}

/// The words of the export of a net whose subnet places hold `subnets`, each
/// reason with its message shortened to what tells it apart.
fn said(subnets: Vec<(&str, Net)>) -> Vec<String> {
    let mut b = NetBuilder::new();
    for (name, subnet) in subnets {
        b.subnet_place(name, subnet);
    }
    let refused = b.build().unwrap().export_marking().unwrap_err();
    refused
        .to_string()
        .split("; also, ")
        .map(|reason| {
            [
                (" holds a subnet that cannot be saved", ""),
                ("a speed below 0 is not written down", "below 0"),
                (NO_TEMPLATE, "no template"),
            ]
            .iter()
            .fold(reason.to_owned(), |said, (from, to)| said.replace(from, to))
        })
        .collect()
}

/// `Yard`: `Speed` with this many tokens no save writes, and, `with_plain`,
/// `Plain`, a place not marked.
fn yard(bad: usize, with_plain: bool) -> Net {
    let mut templates = Templates::new();
    templates.register("Yard", move |_: &Params| {
        let mut b = NetBuilder::new();
        let speeds = b.place::<Speed>("Speed");
        b.serializable(speeds);
        b.seed(speeds, vec![UNWRITTEN; bad]);
        if with_plain {
            b.place::<u32>("Plain");
        }
        b.build()
    });
    templates.build("Yard", &Params::new()).unwrap()
}

#[test]
fn four_subnets_with_bad_tokens_do_not_hide_one_without_a_template() {
    let told = said(vec![
        ("A", yard(1, false)),
        ("B", yard(1, false)),
        ("C", yard(1, false)),
        ("D", yard(1, false)),
        ("Shed", cabin([])),
    ]);
    let token = |name: &str, at: usize| {
        format!(
            "place \"{name}\" (PlaceId({at})): place \"Speed\" (PlaceId(0)): token TokenId(0) \
             cannot be serialised: below 0"
        )
    };
    assert_eq!(
        told,
        [
            token("A", 0),
            token("B", 1),
            format!("{}, and 1 more", token("C", 2)),
            "place \"Shed\" (PlaceId(4)): no template".to_owned(),
        ]
    );
}

/// Nor a reason of another kind beside a subnet's own bad tokens; each reason
/// names the subnet place it is met in.
#[test]
fn nor_a_place_not_marked_in_a_later_subnet() {
    let told = said(vec![
        ("A", yard(2, false)),
        ("B", yard(2, false)),
        ("C", yard(2, false)),
        ("D", yard(1, true)),
    ]);
    let token = |name: &str, at: usize, token: usize| {
        format!(
            "place \"{name}\" (PlaceId({at})): place \"Speed\" (PlaceId(0)): token \
             TokenId({token}) cannot be serialised: below 0"
        )
    };
    assert_eq!(
        told,
        [
            token("A", 0, 0),
            token("A", 0, 1),
            format!("{}, and 4 more", token("B", 1, 0)),
            "place \"D\" (PlaceId(3)): place \"Plain\" (PlaceId(1)) is not marked serializable"
                .to_owned(),
        ]
    );
}

/// A reason two subnets deep names both places, the outer first.
#[test]
fn a_reason_two_subnets_deep_names_both_places() {
    let mut templates = Templates::new();
    templates.register("Street", |_: &Params| {
        let mut b = NetBuilder::new();
        b.subnet_place("Home", yard(1, true));
        b.build()
    });
    let street = templates.build("Street", &Params::new()).unwrap();
    let within = "place \"Town\" (PlaceId(0)): place \"Home\" (PlaceId(0)): place";
    assert_eq!(
        said(vec![("Town", street)]),
        [
            format!(
                "{within} \"Speed\" (PlaceId(0)): token TokenId(0) cannot be serialised: below 0"
            ),
            format!("{within} \"Plain\" (PlaceId(1)) is not marked serializable"),
        ]
    );
}
