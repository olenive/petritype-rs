//! A binding function is read as declared, for a wire and a drawing to
//! write it from: [`BindingFunction::info`] says what it is, a standard one
//! with its members as named (the arcs, the arc, its least and its most,
//! each bound a number or a net parameter), a designer's by its name; and a
//! net tells each transition's binding function and, arc by arc, which
//! input arcs it decides (`rules/enabling.md` 16, 22), arcs of a number and
//! arcs of all alike, as `chosen_by_binding_function`. A snapshot tells the
//! same as its net.

use petritype::{
    BindingBound, BindingFunction, BindingFunctionInfo, Candidates, InhibitorArc, Lent, Net,
    NetBuilder, Parameter, ResetArc, TakeArc, TransitionInfo,
};

fn strings(names: &[&str]) -> Vec<String> {
    names.iter().map(|&name| name.to_owned()).collect()
}

/// `Merge` takes all of `A` along `a` and all of `B` along `b`, at least 1
/// of each, and passes them on into `C`, whose capacity is 5, deciding by
/// `binding`; the net has the parameters `low` and `high`. `Wait`, beside
/// it, has no binding function.
fn merging(binding: impl Into<BindingFunction>) -> Net {
    let mut b = NetBuilder::new();
    let a = b.place::<u32>("A");
    let bb = b.place::<u32>("B");
    let c = b.place::<u32>("C");
    let idle = b.place::<u32>("Idle");
    let done = b.place::<u32>("Done");
    b.capacity(c, 5);
    b.param("low", 1_u32);
    b.param("high", 3_u32);
    b.seed(a, [1, 2, 3]);
    b.seed(bb, [4, 5, 6, 7]);
    let pass = |tokens: Vec<Lent<u32>>| tokens.into_iter().map(Lent::pass_on).collect::<Vec<_>>();
    b.transition(
        "Merge",
        (
            ResetArc::new(a).at_least(1).named("a"),
            ResetArc::new(bb).at_least(1).named("b"),
        ),
        (
            c.named("from_a").passing_on("a"),
            c.named("from_b").passing_on("b"),
        ),
        move |a: Vec<Lent<u32>>, b: Vec<Lent<u32>>| (pass(a), pass(b)),
    )
    .inline()
    .binding_function(binding);
    b.transition(
        "Wait",
        (TakeArc::new(idle).named("x"),),
        (done.named("y"),),
        |x: Lent<u32>| (*x,),
    )
    .inline();
    b.build().expect("the net builds")
}

fn transition<'a>(net: &'a Net, name: &str) -> TransitionInfo<'a> {
    net.transitions()
        .map(|(_, info)| info)
        .find(|info| info.name == name)
        .expect("a transition of the net")
}

#[test]
fn each_standard_one_reads_with_its_members_as_declared() {
    let low = || BindingBound::Parameter("low".into());
    let high = || BindingBound::Parameter("high".into());
    let fits = BindingFunction::from(BindingFunction::as_much_as_fits("a"));
    assert_eq!(
        fits.info(),
        BindingFunctionInfo::AsMuchAsFits {
            arc: "a",
            least: None,
            most: None
        }
    );
    let bounded = BindingFunction::from(BindingFunction::as_much_as_fits("a").least(1).most(2));
    assert_eq!(
        bounded.info(),
        BindingFunctionInfo::AsMuchAsFits {
            arc: "a",
            least: Some(&BindingBound::Number(1)),
            most: Some(&BindingBound::Number(2)),
        }
    );
    let by_parameters = BindingFunction::from(
        BindingFunction::as_much_as_fits("b")
            .least(Parameter::named("low"))
            .most(Parameter::named("high")),
    );
    assert_eq!(
        by_parameters.info(),
        BindingFunctionInfo::AsMuchAsFits {
            arc: "b",
            least: Some(&low()),
            most: Some(&high()),
        }
    );
    let most_alone = BindingFunction::from(BindingFunction::as_much_as_fits("b").most(4));
    assert_eq!(
        most_alone.info(),
        BindingFunctionInfo::AsMuchAsFits {
            arc: "b",
            least: None,
            most: Some(&BindingBound::Number(4)),
        }
    );
    assert_eq!(
        BindingFunction::declaration_order(&[]).info(),
        BindingFunctionInfo::DeclarationOrder { arcs: &[] }
    );
    assert_eq!(
        BindingFunction::declaration_order(&["b", "a"]).info(),
        BindingFunctionInfo::DeclarationOrder {
            arcs: &strings(&["b", "a"])
        },
        "as named, in the order named"
    );
    assert_eq!(
        BindingFunction::even_shares(&["a", "b"]).info(),
        BindingFunctionInfo::EvenShares {
            arcs: &strings(&["a", "b"])
        }
    );
    assert_eq!(
        BindingFunction::even_shares(&[]).info(),
        BindingFunctionInfo::EvenShares { arcs: &[] }
    );
}

/// Two parcels at most, the heaviest first, and every spare.
fn heaviest_two<'a>(
    parcels: Candidates<'a, u32>,
    spare: Candidates<'a, u32>,
    _pallet: &u32,
) -> Option<(Vec<&'a u32>, Vec<&'a u32>)> {
    let mut heaviest = parcels.to_vec();
    heaviest.sort_by(|a, b| b.cmp(a));
    heaviest.truncate(2);
    Some((heaviest, spare.to_vec()))
}

/// `Load` takes two parcels from `Shelf`, which its binding function picks,
/// every spare from `Spares`, which it decides too, and a pallet, which the
/// engine picks, while `Block` holds none.
fn loading() -> Net {
    let mut b = NetBuilder::new();
    let shelf = b.place::<u32>("Shelf");
    let spares = b.place::<u32>("Spares");
    let pallets = b.place::<u32>("Pallets");
    let block = b.place::<u32>("Block");
    let loaded = b.place::<u32>("Loaded");
    b.seed(shelf, [3, 9, 4, 8]);
    b.seed(spares, [1]);
    b.seed(pallets, [20]);
    b.transition(
        "Load",
        (
            TakeArc::new(shelf).list_of(2).named("parcels"),
            ResetArc::new(spares).named("spare"),
            TakeArc::new(pallets).named("pallet"),
        ),
        (loaded.named("loaded"),),
        |parcels: Vec<Lent<u32>>, _spare: Vec<Lent<u32>>, _pallet: Lent<u32>| {
            (parcels.iter().map(|parcel| **parcel).sum::<u32>(),)
        },
    )
    .inline()
    .inhibitor(InhibitorArc::new(block).named("blocked"))
    .binding_function(BindingFunction::function(
        "heaviest_two",
        ("parcels", "spare", "pallet"),
        ("parcels", "spare"),
        heaviest_two,
    ));
    b.build().expect("the net builds")
}

#[test]
fn a_designer_s_reads_by_its_name() {
    let net = loading();
    let load = transition(&net, "Load");
    let function = load.binding_function.expect("Load has a binding function");
    assert_eq!(
        function.info(),
        BindingFunctionInfo::Function {
            name: "heaviest_two"
        }
    );
}

/// Each kind decides the arcs the rules say, in declaration order whatever
/// the order named, and a net tells them arc by arc.
#[test]
fn a_net_tells_the_arcs_a_standard_one_decides() {
    let cases: [(BindingFunction, [bool; 2]); 6] = [
        (BindingFunction::as_much_as_fits("b").into(), [false, true]),
        (
            BindingFunction::as_much_as_fits("a")
                .least(Parameter::named("low"))
                .most(Parameter::named("high"))
                .into(),
            [true, false],
        ),
        (BindingFunction::declaration_order(&[]), [true, true]),
        (
            BindingFunction::declaration_order(&["b", "a"]),
            [true, true],
        ),
        (BindingFunction::even_shares(&["a"]), [true, false]),
        (BindingFunction::even_shares(&[]), [true, true]),
    ];
    for (binding, decided) in cases {
        let net = merging(binding.clone());
        let merge = transition(&net, "Merge");
        assert_eq!(merge.binding_function, Some(&binding));
        assert_eq!(merge.chosen_by_binding_function, decided, "{binding:?}");
        let wait = transition(&net, "Wait");
        assert_eq!(wait.binding_function, None);
        assert_eq!(wait.chosen_by_binding_function, [false]);
    }
}

/// A designer's decides each arc it asks for as candidates, an arc of a
/// number and an arc of all alike, and not the arc the engine picks for it
/// nor an inhibitor arc, which takes nothing.
#[test]
fn a_net_tells_the_arcs_a_designer_s_decides_of_a_number_or_of_all() {
    let net = loading();
    let load = transition(&net, "Load");
    assert_eq!(
        load.input_names,
        strings(&["parcels", "spare", "pallet", "blocked"])
    );
    assert_eq!(load.chosen_by_binding_function, [true, true, false, false]);
}

#[test]
fn a_snapshot_tells_the_same_as_its_net() {
    for net in [loading(), merging(BindingFunction::even_shares(&["b"]))] {
        let snapshot = net.snapshot().expect("a snapshot of the net");
        let told = |infos: Vec<TransitionInfo<'_>>| {
            infos
                .into_iter()
                .map(|info| {
                    (
                        info.name.to_owned(),
                        info.binding_function.cloned(),
                        info.chosen_by_binding_function.to_vec(),
                    )
                })
                .collect::<Vec<_>>()
        };
        let of_net = told(net.transitions().map(|(_, info)| info).collect());
        assert!(of_net.iter().any(|(_, function, _)| function.is_some()));
        assert_eq!(
            told(snapshot.transitions().map(|(_, info)| info).collect()),
            of_net
        );
    }
}
