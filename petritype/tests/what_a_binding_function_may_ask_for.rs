//! What a binding function may ask for, checked when its net is built: each
//! name it asks for is an input arc, an output arc or a net parameter; it
//! decides each input arc that takes it names as `Candidates`, and each
//! arc of all it names; an arc of all it decides has no filter over all and
//! no reach entry following it; a survey it reads has no arc of all and no
//! arc it decides beside it; a batch transition has none; and what it
//! gives is the arcs it decides. Each
//! refusal names the transition, the function and what it asks for, and
//! says why.

use petritype::{
    BindingFunction, BindingFunctionRefusal, BuildError, Candidates, Filter, Guard, InhibitorArc,
    Lent, Level, Named, Net, NetBuilder, Reach, ReadArc, ResetArc, SurveyArc, TakeArc,
};

/// How `T`'s output arcs are declared.
#[derive(Clone, Copy)]
enum Outputs {
    /// One token into `Out`, along `out`.
    Out,
    /// Beside `out`, an arc named `a` into `A`, passing on `a`.
    BackIntoA,
    /// An arc named `a` into `Out`.
    AIntoOut,
}

/// `T` takes all from `A` along `a`, one from `B` along `b`, reads one from
/// `C` along `c`, surveys `S` along `s` and is inhibited by `I`; it puts
/// one token into `Out` as `outputs` says. `binding_function` is its
/// binding function, and the net has the parameters `params`.
fn net_of(
    binding_function: BindingFunction,
    outputs: Outputs,
    params: &[&str],
) -> Result<Net, BuildError> {
    let mut b = NetBuilder::new();
    let a = b.place::<u32>("A");
    let bb = b.place::<u32>("B");
    let c = b.place::<u32>("C");
    let s = b.place::<u32>("S");
    let i = b.place::<u32>("I");
    let out = b.place::<u32>("Out");
    for &param in params {
        b.param(param, 2_u32);
    }
    b.seed(a, [1, 2]);
    b.seed(bb, [3]);
    b.seed(c, [4]);
    b.seed(s, [5]);
    let inputs = (
        ResetArc::new(a).named("a"),
        TakeArc::new(bb).named("b"),
        ReadArc::new(c).named("c"),
        SurveyArc::new(s).named("s"),
    );
    let function = |_: Vec<Lent<u32>>, _: Lent<u32>, _: &u32, _: Vec<&u32>| (0_u32,);
    match outputs {
        Outputs::Out => {
            b.transition("T", inputs, (out.named("out"),), function)
                .inhibitor(InhibitorArc::new(i).named("i"))
                .binding_function(binding_function);
        }
        Outputs::BackIntoA => {
            b.transition(
                "T",
                inputs,
                (out.named("out"), a.named("a").passing_on("a")),
                |a: Vec<Lent<u32>>, _: Lent<u32>, _: &u32, _: Vec<&u32>| {
                    (0_u32, a.into_iter().map(Lent::pass_on).collect::<Vec<_>>())
                },
            )
            .inhibitor(InhibitorArc::new(i).named("i"))
            .binding_function(binding_function);
        }
        Outputs::AIntoOut => {
            b.transition("T", inputs, (out.named("a"),), function)
                .inhibitor(InhibitorArc::new(i).named("i"))
                .binding_function(binding_function);
        }
    }
    b.build()
}

/// The refusal of a net that is refused for its binding function, and its
/// words.
fn refused(built: Result<Net, BuildError>) -> (BindingFunctionRefusal, String) {
    match built {
        Err(error @ BuildError::BindingFunctionRefused { .. }) => {
            let words = error.to_string();
            let BuildError::BindingFunctionRefused {
                transition,
                refusal,
                ..
            } = error
            else {
                unreachable!()
            };
            assert_eq!(transition, "T", "{words}");
            (*refusal, words)
        }
        Err(other) => panic!("refused for something else: {other}"),
        Ok(_) => panic!("the net was built"),
    }
}

/// `f`, a binding function named after its own name, that gives `a`.
macro_rules! giving_a {
    ($f:ident, ($($asks:expr),*)) => {
        BindingFunction::function(stringify!($f), ($($asks,)*), ("a",), $f)
    };
}

/// `f`, a binding function named after its own name, that gives nothing.
macro_rules! giving_none {
    ($f:ident, ($($asks:expr),*)) => {
        BindingFunction::function(stringify!($f), ($($asks,)*), (), $f)
    };
}

// ----- what it may ask for ---------------------------------------------------------

#[test]
fn an_arc_it_decides_the_arcs_the_engine_picks_an_output_arc_and_a_parameter() {
    fn every<'a>(
        a: Candidates<'a, u32>,
        b: &u32,
        c: &u32,
        s: &[&u32],
        out: &Level<i64>,
        limit: &u32,
    ) -> Option<(Vec<&'a u32>,)> {
        let _ = (b, c, s, out, limit);
        Some((a.to_vec(),))
    }
    net_of(
        giving_a!(every, ("a", "b", "c", "s", "out", "limit")),
        Outputs::Out,
        &["limit"],
    )
    .expect("the net builds");
}

#[test]
fn an_input_arc_and_an_output_arc_of_one_name_into_one_place() {
    fn same(a: Candidates<'_, u32>) -> Option<(Vec<&u32>,)> {
        Some((a.to_vec(),))
    }
    net_of(giving_a!(same, ("a")), Outputs::BackIntoA, &[]).expect("the input arc is meant");
}

#[test]
fn a_survey_on_a_place_no_arc_of_all_takes_from() {
    fn survey<'a>(a: Candidates<'a, u32>, s: &[&u32]) -> Option<(Vec<&'a u32>,)> {
        let _ = s;
        Some((a.to_vec(),))
    }
    net_of(giving_a!(survey, ("a", "s")), Outputs::Out, &[]).expect("the net builds");
}

#[test]
fn an_arc_of_all_it_does_not_name_is_left_to_the_default() {
    fn none_of_all(b: &u32) -> Option<()> {
        let _ = b;
        Some(())
    }
    net_of(giving_none!(none_of_all, ("b")), Outputs::Out, &[]).expect("the net builds");
}

// ----- what it is refused --------------------------------------------------------

#[test]
fn it_asks_for_nothing() {
    fn nothing() -> Option<()> {
        None
    }
    let (refusal, words) = refused(net_of(giving_none!(nothing, ()), Outputs::Out, &[]));
    assert_eq!(
        refusal,
        BindingFunctionRefusal::HandedNothing {
            function: "nothing".to_owned()
        }
    );
    assert_eq!(
        words,
        "the binding function \"nothing\" of transition \"T\" asks for nothing, so it gives one \
         answer always; it names the input arcs and parameters it asks for as its arguments. It \
         names each arc of all it decides, and what it reads"
    );
}

#[test]
fn it_asks_for_one_name_twice() {
    fn twice<'a>(a: Candidates<'a, u32>, again: Candidates<'a, u32>) -> Option<(Vec<&'a u32>,)> {
        let _ = again;
        Some((a.to_vec(),))
    }
    let (refusal, words) = refused(net_of(giving_a!(twice, ("a", "a")), Outputs::Out, &[]));
    assert!(matches!(refusal, BindingFunctionRefusal::AskedTwice { name, .. } if name == "a"));
    assert_eq!(
        words,
        "the binding function \"twice\" of transition \"T\" asks for \"a\" twice"
    );
}

#[test]
fn a_name_that_names_nothing() {
    fn stray<'a>(a: Candidates<'a, u32>, missing: &u32) -> Option<(Vec<&'a u32>,)> {
        let _ = missing;
        Some((a.to_vec(),))
    }
    let (refusal, words) = refused(net_of(
        giving_a!(stray, ("a", "missing")),
        Outputs::Out,
        &[],
    ));
    assert_eq!(
        refusal,
        BindingFunctionRefusal::NoSuchInput {
            function: "stray".to_owned(),
            name: "missing".to_owned()
        }
    );
    assert_eq!(
        words,
        "the binding function \"stray\" of transition \"T\" asks for \"missing\", which is \
         neither an arc of the transition nor a parameter of the net"
    );
}

#[test]
fn a_name_both_an_input_arc_and_an_output_arc_into_another_place() {
    fn both(a: Candidates<'_, u32>) -> Option<(Vec<&u32>,)> {
        Some((a.to_vec(),))
    }
    let (refusal, words) = refused(net_of(giving_a!(both, ("a")), Outputs::AIntoOut, &[]));
    assert_eq!(
        refusal,
        BindingFunctionRefusal::InputAndOutput {
            function: "both".to_owned(),
            name: "a".to_owned(),
            from: "A".to_owned(),
            into: "Out".to_owned()
        }
    );
    assert_eq!(
        words,
        "the binding function \"both\" of transition \"T\" asks for \"a\", which names both input \
         arc \"a\", from place \"A\", and output arc \"a\", into place \"Out\", so it could be \
         handed either: name the two arcs apart"
    );
}

#[test]
fn a_name_both_an_output_arc_and_a_parameter() {
    fn both<'a>(a: Candidates<'a, u32>, out: &Level<i64>) -> Option<(Vec<&'a u32>,)> {
        let _ = out;
        Some((a.to_vec(),))
    }
    let (refusal, words) = refused(net_of(
        giving_a!(both, ("a", "out")),
        Outputs::Out,
        &["out"],
    ));
    assert!(matches!(
        refusal,
        BindingFunctionRefusal::OutputAndParameter { name, into, .. } if name == "out" && into == "Out"
    ));
    assert_eq!(
        words,
        "the binding function \"both\" of transition \"T\" asks for \"out\", which names both \
         output arc \"out\", into place \"Out\", and a parameter of the net, so it could be \
         handed either: name the arc or the parameter otherwise"
    );
}

#[test]
fn an_inhibitor_arc() {
    fn inhibitor<'a>(a: Candidates<'a, u32>, i: &u32) -> Option<(Vec<&'a u32>,)> {
        let _ = i;
        Some((a.to_vec(),))
    }
    fn inhibitor_candidates<'a>(
        a: Candidates<'a, u32>,
        i: Candidates<'a, u32>,
    ) -> Option<(Vec<&'a u32>,)> {
        let _ = i;
        Some((a.to_vec(),))
    }
    let tail = "an inhibitor arc, which hands nothing; a binding function is handed the tokens of \
                the arcs that take or read, the candidates of the arcs it decides, the levels of \
                the places of the arcs it names and the net's parameters";
    let (refusal, words) = refused(net_of(giving_a!(inhibitor, ("a", "i")), Outputs::Out, &[]));
    assert!(matches!(
        refusal,
        BindingFunctionRefusal::AsksForInhibitor { arc, as_candidates: false, .. } if arc == "i"
    ));
    assert_eq!(
        words,
        format!("the binding function \"inhibitor\" of transition \"T\" asks for \"i\", {tail}")
    );
    let (refusal, words) = refused(net_of(
        giving_a!(inhibitor_candidates, ("a", "i")),
        Outputs::Out,
        &[],
    ));
    assert!(matches!(
        refusal,
        BindingFunctionRefusal::AsksForInhibitor {
            as_candidates: true,
            ..
        }
    ));
    assert_eq!(
        words,
        format!(
            "the binding function \"inhibitor_candidates\" of transition \"T\" asks for \"i\" as \
             Candidates, {tail}"
        )
    );
}

#[test]
fn candidates_on_a_read_arc() {
    fn read<'a>(a: Candidates<'a, u32>, c: Candidates<'a, u32>) -> Option<(Vec<&'a u32>,)> {
        let _ = c;
        Some((a.to_vec(),))
    }
    let (refusal, words) = refused(net_of(giving_a!(read, ("a", "c")), Outputs::Out, &[]));
    assert!(matches!(
        refusal,
        BindingFunctionRefusal::CandidatesOfRead { arc, survey: false, .. } if arc == "c"
    ));
    assert_eq!(
        words,
        "the binding function \"read\" of transition \"T\" asks for \"c\" as Candidates, but it \
         is a read arc, which reads the tokens the engine picks: a binding function decides only \
         arcs that take. Take it as a guard takes the arc"
    );
}

#[test]
fn candidates_on_a_survey_arc() {
    fn survey<'a>(a: Candidates<'a, u32>, s: Candidates<'a, u32>) -> Option<(Vec<&'a u32>,)> {
        let _ = s;
        Some((a.to_vec(),))
    }
    let (refusal, words) = refused(net_of(giving_a!(survey, ("a", "s")), Outputs::Out, &[]));
    assert!(matches!(
        refusal,
        BindingFunctionRefusal::CandidatesOfRead { survey: true, .. }
    ));
    assert_eq!(
        words,
        "the binding function \"survey\" of transition \"T\" asks for \"s\" as Candidates, but it \
         is a survey arc, which reads what the firing's takes leave: a binding function decides \
         only arcs that take. Take it as a guard takes the arc"
    );
}

#[test]
fn candidates_on_an_arc_of_a_number_which_it_picks() {
    fn fixed<'a>(
        a: Candidates<'a, u32>,
        b: Candidates<'a, u32>,
    ) -> Option<(Vec<&'a u32>, Vec<&'a u32>)> {
        Some((a.to_vec(), b.iter().copied().take(1).collect()))
    }
    net_of(
        BindingFunction::function("fixed", ("a", "b"), ("a", "b"), fixed),
        Outputs::Out,
        &[],
    )
    .expect("the net builds");
}

#[test]
fn candidates_on_an_output_arc() {
    fn output<'a>(a: Candidates<'a, u32>, out: Candidates<'a, u32>) -> Option<(Vec<&'a u32>,)> {
        let _ = out;
        Some((a.to_vec(),))
    }
    let (refusal, words) = refused(net_of(giving_a!(output, ("a", "out")), Outputs::Out, &[]));
    assert!(matches!(
        refusal,
        BindingFunctionRefusal::CandidatesOfOutput { arc, into, .. } if arc == "out" && into == "Out"
    ));
    assert_eq!(
        words,
        "the binding function \"output\" of transition \"T\" asks for \"out\", output arc \"out\" \
         into place \"Out\", as Candidates; an output arc hands the Level of its place, and only \
         an input arc that takes is handed candidates"
    );
}

#[test]
fn candidates_on_a_parameter() {
    fn parameter<'a>(
        a: Candidates<'a, u32>,
        limit: Candidates<'a, u32>,
    ) -> Option<(Vec<&'a u32>,)> {
        let _ = limit;
        Some((a.to_vec(),))
    }
    let (refusal, words) = refused(net_of(
        giving_a!(parameter, ("a", "limit")),
        Outputs::Out,
        &["limit"],
    ));
    assert!(matches!(
        refusal,
        BindingFunctionRefusal::CandidatesOfParameter { name, .. } if name == "limit"
    ));
    assert_eq!(
        words,
        "the binding function \"parameter\" of transition \"T\" asks for \"limit\", a parameter \
         of the net, as Candidates; only an input arc that takes is handed candidates: take it \
         as &T, the parameter's type"
    );
}

#[test]
fn an_arc_of_all_asked_for_other_than_as_candidates() {
    fn otherwise(a: &[&u32]) -> Option<()> {
        let _ = a;
        None
    }
    fn as_a_level(a: &Level<i64>) -> Option<()> {
        let _ = a;
        None
    }
    for (made, name) in [
        (giving_none!(otherwise, ("a")), "otherwise"),
        (giving_none!(as_a_level, ("a")), "as_a_level"),
    ] {
        let (refusal, words) = refused(net_of(made, Outputs::Out, &[]));
        assert!(matches!(
            refusal,
            BindingFunctionRefusal::AllNotAsCandidates { arc, .. } if arc == "a"
        ));
        assert_eq!(
            words,
            format!(
                "the binding function {name:?} of transition \"T\" asks for \"a\", input arc \
                 \"a\", which takes all, as other than Candidates; a binding function decides \
                 each arc of all it names, handed its candidates, since what the arc would take \
                 otherwise depends on the function's own answer: take it as Candidates<'_, T>"
            )
        );
    }
}

/// `Take` takes all from `Stock` along `a`, with `filter` on the arc.
fn taking_with(filter: Filter) -> Result<Net, BuildError> {
    fn decides(a: Candidates<'_, u32>) -> Option<(Vec<&u32>,)> {
        Some((a.to_vec(),))
    }
    let mut b = NetBuilder::new();
    let stock = b.place::<u32>("Stock");
    let out = b.place::<u32>("Out");
    b.transition(
        "T",
        (ResetArc::new(stock).filter(filter).named("a"),),
        (out.named("out"),),
        |a: Vec<Lent<u32>>| (u32::try_from(a.len()).unwrap_or(0),),
    )
    .binding_function(giving_a!(decides, ("a")));
    b.build()
}

#[test]
fn a_filter_over_all_on_an_arc_it_decides() {
    let mut b = NetBuilder::new();
    let stock = b.place::<u32>("Stock");
    let out = b.place::<u32>("Out");
    fn decides(a: Candidates<'_, u32>) -> Option<(Vec<&u32>,)> {
        Some((a.to_vec(),))
    }
    b.transition(
        "T",
        (ResetArc::new(stock)
            .filter_all("first", |tokens: &[&u32]| {
                tokens.iter().copied().take(1).collect()
            })
            .named("a"),),
        (out.named("out"),),
        |a: Vec<Lent<u32>>| (u32::try_from(a.len()).unwrap_or(0),),
    )
    .binding_function(giving_a!(decides, ("a")));
    let (refusal, words) = refused(b.build());
    assert!(matches!(
        refusal,
        BindingFunctionRefusal::FilterOverAll { arc, filter, .. } if arc == "a" && filter == "first"
    ));
    assert_eq!(
        words,
        "input arc \"a\" of transition \"T\" has the filter over all \"first\", and the binding \
         function \"decides\" of transition \"T\" decides it; only one of them chooses the arc's \
         tokens: give the arc a filter of one token, or leave the choice to the binding function"
    );
}

#[test]
fn a_filter_of_one_token_on_an_arc_it_decides() {
    taking_with(Filter::function("nonzero", |token: &u32| *token != 0)).expect("the net builds");
}

#[test]
fn a_survey_it_reads_on_a_place_where_an_arc_of_all_takes() {
    fn survey<'a>(a: Candidates<'a, u32>, s: &[&u32]) -> Option<(Vec<&'a u32>,)> {
        let _ = s;
        Some((a.to_vec(),))
    }
    fn survey_beside_the_default(b: &u32, s: &[&u32]) -> Option<()> {
        let _ = (b, s);
        Some(())
    }
    let built = |binding_function: BindingFunction, take_b: bool| {
        let mut b = NetBuilder::new();
        let a = b.place::<u32>("A");
        let bb = b.place::<u32>("B");
        let out = b.place::<u32>("Out");
        if take_b {
            b.transition(
                "T",
                (
                    ResetArc::new(a).named("a"),
                    TakeArc::new(bb).named("b"),
                    SurveyArc::new(a).named("s"),
                ),
                (out.named("out"),),
                |_: Vec<Lent<u32>>, _: Lent<u32>, _: Vec<&u32>| (0_u32,),
            )
            .binding_function(binding_function);
        } else {
            b.transition(
                "T",
                (ResetArc::new(a).named("a"), SurveyArc::new(a).named("s")),
                (out.named("out"),),
                |_: Vec<Lent<u32>>, _: Vec<&u32>| (0_u32,),
            )
            .binding_function(binding_function);
        }
        b.build()
    };
    let tail = "a survey arc on place \"A\", where input arc \"a\" takes all: the survey reads \
                what the firing's takes leave, and so what the function's own answer leaves, \
                which it cannot be handed before it answers";
    let (refusal, words) = refused(built(giving_a!(survey, ("a", "s")), false));
    assert_eq!(
        refusal,
        BindingFunctionRefusal::SurveyBesideTake {
            function: "survey".to_owned(),
            arc: "s".to_owned(),
            place: "A".to_owned(),
            takes: "a".to_owned(),
            picks: false
        }
    );
    assert_eq!(
        words,
        format!("the binding function \"survey\" of transition \"T\" asks for \"s\", {tail}")
    );
    let (_, words) = refused(built(
        giving_none!(survey_beside_the_default, ("b", "s")),
        true,
    ));
    assert_eq!(
        words,
        format!(
            "the binding function \"survey_beside_the_default\" of transition \"T\" asks for \
             \"s\", {tail}"
        ),
        "an arc of all left to the default takes there too"
    );
}

#[test]
fn an_arc_of_all_whose_number_a_reach_entry_follows() {
    fn decides(parts: Candidates<'_, u32>) -> Option<(Vec<&u32>,)> {
        Some((parts.to_vec(),))
    }
    let unit = {
        let mut b = NetBuilder::new();
        let inside = b.place::<u32>("Box");
        b.capacity(inside, 5);
        b.exposed();
        b.build().expect("a unit")
    };
    let mut b = NetBuilder::new();
    let parts = b.place::<u32>("Parts");
    let units = b.place_nested::<Net>("Units");
    let done = b.place_nested::<Net>("Done");
    b.seed(parts, [1, 2]);
    b.seed(units, [unit]);
    b.transition(
        "T",
        (
            ResetArc::new(parts).named("parts"),
            TakeArc::new(units)
                .reaching([Reach::new("Box").as_many_as("parts")])
                .named("unit"),
        ),
        (done.named("done").passing_on("unit"),),
        |_: Vec<Lent<u32>>, unit: Lent<Net>| (unit.pass_on(),),
    )
    .binding_function(BindingFunction::function(
        "decides",
        ("parts",),
        ("parts",),
        decides,
    ));
    let (refusal, words) = refused(b.build());
    assert_eq!(
        refusal,
        BindingFunctionRefusal::FollowedByReach {
            function: "decides".to_owned(),
            arc: "parts".to_owned(),
            reach: "Box".to_owned(),
            reaching: "unit".to_owned()
        }
    );
    assert_eq!(
        words,
        "the binding function \"decides\" of transition \"T\" decides input arc \"parts\", whose \
         number the reach of \"Box\" on input arc \"unit\" follows; a binding function decides \
         no arc of all whose number a reach entry follows, since it is handed no level in a \
         carried net"
    );
}

#[test]
fn a_batch_transition_declares_none() {
    fn batch(b: &[&u32]) -> Option<()> {
        let _ = b;
        None
    }
    let mut b = NetBuilder::new();
    let bb = b.place::<u32>("B");
    let out = b.place::<u32>("Out");
    b.transition(
        "T",
        (TakeArc::new(bb).list_of(1).named("b"),),
        (out.named("out"),),
        |b: Vec<Lent<u32>>| (b.iter().map(|token| **token).collect::<Vec<u32>>(),),
    )
    .batch()
    .binding_function(giving_none!(batch, ("b")));
    let (refusal, words) = refused(b.build());
    assert_eq!(
        refusal,
        BindingFunctionRefusal::OnBatch {
            function: "batch".to_owned()
        }
    );
    assert_eq!(
        words,
        "transition \"T\" fires in batches and declares the binding function \"batch\"; a batch \
         transition declares none: no arc of it takes all, and a binding function's choice of \
         tokens is not defined for each time of a batch firing"
    );
}

// ----- what its types say ---------------------------------------------------------

#[test]
fn an_argument_of_another_type_than_its_name_hands() {
    fn picked<'a>(a: Candidates<'a, u32>, b: &u64) -> Option<(Vec<&'a u32>,)> {
        let _ = b;
        Some((a.to_vec(),))
    }
    fn listed<'a>(a: Candidates<'a, u32>, b: &[&u32]) -> Option<(Vec<&'a u32>,)> {
        let _ = b;
        Some((a.to_vec(),))
    }
    fn level<'a>(a: Candidates<'a, u32>, out: &u32) -> Option<(Vec<&'a u32>,)> {
        let _ = out;
        Some((a.to_vec(),))
    }
    fn parameter<'a>(a: Candidates<'a, u32>, limit: &i32) -> Option<(Vec<&'a u32>,)> {
        let _ = limit;
        Some((a.to_vec(),))
    }
    fn decided(a: Candidates<'_, u64>) -> Option<(Vec<&u64>,)> {
        Some((a.to_vec(),))
    }
    let level_type = std::any::type_name::<Level<i64>>();
    let cases = [
        (
            giving_a!(picked, ("a", "b")),
            "b",
            "&u64",
            "&u32".to_owned(),
        ),
        (
            giving_a!(listed, ("a", "b")),
            "b",
            "&[&u32]",
            "&u32".to_owned(),
        ),
        (
            giving_a!(level, ("a", "out")),
            "out",
            "&u32",
            format!("&{level_type}"),
        ),
        (
            giving_a!(parameter, ("a", "limit")),
            "limit",
            "&i32",
            "&u32".to_owned(),
        ),
        (
            giving_a!(decided, ("a")),
            "a",
            "Candidates<'_, u64>",
            "Candidates<'_, u32>".to_owned(),
        ),
    ];
    for (made, input, asked, hands) in cases {
        let name = made.name().to_owned();
        let (refusal, words) = refused(net_of(made, Outputs::Out, &["limit"]));
        assert_eq!(
            refusal,
            BindingFunctionRefusal::TypeMismatch {
                function: name.clone(),
                input: input.to_owned(),
                hands: hands.clone(),
                asked: asked.to_owned()
            }
        );
        assert_eq!(
            words,
            format!(
                "the binding function {name:?} of transition \"T\" asks for {input:?} as \
                 `{asked}`, but {input:?} hands a binding function `{hands}`"
            )
        );
    }
}

#[test]
fn what_it_gives_is_the_arcs_it_decides_each_once() {
    fn two<'a>(a: Candidates<'a, u32>) -> Option<(Vec<&'a u32>, Vec<&'a u32>)> {
        Some((a.to_vec(), Vec::new()))
    }
    fn picks<'a>(a: Candidates<'a, u32>, b: &'a u32) -> Option<(Vec<&'a u32>, Vec<&'a u32>)> {
        Some((a.to_vec(), vec![b]))
    }
    fn none(a: Candidates<'_, u32>) -> Option<()> {
        let _ = a;
        Some(())
    }
    fn other_type(a: Candidates<'_, u32>) -> Option<(Vec<&u64>,)> {
        let _ = a;
        Some((Vec::new(),))
    }
    let (refusal, words) = refused(net_of(
        BindingFunction::function("two", ("a",), ("a", "a"), two),
        Outputs::Out,
        &[],
    ));
    assert!(matches!(refusal, BindingFunctionRefusal::GivesTwice { name, .. } if name == "a"));
    assert_eq!(
        words,
        "the binding function \"two\" of transition \"T\" gives \"a\" twice"
    );
    let (refusal, words) = refused(net_of(
        BindingFunction::function("picks", ("a", "b"), ("a", "b"), picks),
        Outputs::Out,
        &[],
    ));
    assert_eq!(
        refusal,
        BindingFunctionRefusal::GivesUndecided {
            function: "picks".to_owned(),
            name: "b".to_owned(),
            decides: vec!["a".to_owned()],
            amounts: Vec::new(),
        }
    );
    assert_eq!(
        words,
        "the binding function \"picks\" of transition \"T\" gives \"b\", which is no arc it \
         decides; it gives the tokens of each arc it asks for as Candidates, and of no other. The \
         arcs it decides: \"a\""
    );
    let (refusal, words) = refused(net_of(
        BindingFunction::function("none", ("a",), (), none),
        Outputs::Out,
        &[],
    ));
    assert!(matches!(refusal, BindingFunctionRefusal::NotGiven { arc, .. } if arc == "a"));
    assert_eq!(
        words,
        "the binding function \"none\" of transition \"T\" gives no tokens for input arc \"a\", \
         which it decides; it gives the tokens of each arc it decides. The arcs it decides: \"a\""
    );
    let (refusal, words) = refused(net_of(
        BindingFunction::function("other_type", ("a",), ("a",), other_type),
        Outputs::Out,
        &[],
    ));
    assert!(matches!(
        refusal,
        BindingFunctionRefusal::GivesTypeMismatch { gives, holds, .. }
            if gives == "Vec<&u64>" && holds == "u32"
    ));
    assert_eq!(
        words,
        "the binding function \"other_type\" of transition \"T\" gives \"a\" as `Vec<&u64>`, but \
         the candidates of input arc \"a\" are `u32`"
    );
}

// ----- its name --------------------------------------------------------------------

fn share(a: Candidates<'_, u32>) -> Option<(Vec<&u32>,)> {
    Some((a.to_vec(),))
}

fn share_first(a: Candidates<'_, u32>) -> Option<(Vec<&u32>,)> {
    Some((a.iter().copied().take(1).collect(),))
}

#[test]
fn a_standard_binding_function_s_name_or_a_standard_filter_s_is_refused() {
    for name in [
        "as_much_as_fits",
        "declaration_order",
        "even_shares",
        "all_of",
        "equal",
    ] {
        let made = BindingFunction::function(name, ("a",), ("a",), share);
        match net_of(made, Outputs::Out, &[]) {
            Err(error @ BuildError::StandardFunctionName { .. }) => assert_eq!(
                error.to_string(),
                format!("a designer's function is named {name:?}, as a standard function is")
            ),
            other => panic!("{name}: {other:?}"),
        }
    }
}

#[test]
fn a_binding_function_named_by_the_empty_string_is_refused() {
    let made = BindingFunction::function("", ("a",), ("a",), share);
    match net_of(made, Outputs::Out, &[]) {
        Err(error @ BuildError::EmptyName { .. }) => {
            assert!(matches!(
                &error,
                BuildError::EmptyName { what: Named::BindingFunctionOf { transition }, .. } if transition == "T"
            ));
        }
        other => panic!("{other:?}"),
    }
}

/// `Merge` and `Other`, each taking all of a place of its own, with the
/// binding functions `first` and `second`, and `Other` the guard `guard`.
fn two(
    first: BindingFunction,
    second: BindingFunction,
    guard: Option<Guard>,
) -> Result<Net, BuildError> {
    let mut b = NetBuilder::new();
    let a = b.place::<u32>("A");
    let bb = b.place::<u32>("B");
    let out = b.place::<u32>("Out");
    let count = |a: Vec<Lent<u32>>| (u32::try_from(a.len()).unwrap_or(0),);
    b.transition(
        "Merge",
        (ResetArc::new(a).named("a"),),
        (out.named("out"),),
        count,
    )
    .binding_function(first);
    let mut other = b.transition(
        "Other",
        (ResetArc::new(bb).named("a"),),
        (out.named("out"),),
        count,
    );
    other.binding_function(second);
    if let Some(guard) = guard {
        other.guard(guard);
    }
    b.build()
}

#[test]
fn one_name_stands_for_one_function_among_binding_functions_guards_and_filters() {
    let duplicate = |built: Result<Net, BuildError>| match built {
        Err(error @ BuildError::DuplicateFunctionName { .. }) => error.to_string(),
        other => panic!("{other:?}"),
    };
    let ending = "; a name names one function in \
                  a net, among its filters, guards, priorities, selector, timings, deadlines, \
                  waits between tries, placement functions and binding functions: name the two \
                  apart";
    let made = || BindingFunction::function("share", ("a",), ("a",), share);
    two(made(), made(), None).expect("one function on two transitions is one name");
    assert_eq!(
        duplicate(two(
            made(),
            BindingFunction::function("share", ("a",), ("a",), share_first),
            None
        )),
        format!(
            "the binding function of transition \"Other\" is named \"share\", as a function of the \
             binding function of transition \"Merge\" is, but is another function{ending}"
        )
    );
    let guard = Guard::function("share", ("a",), |a: &[&u32]| !a.is_empty());
    assert_eq!(
        duplicate(two(made(), made(), Some(guard))),
        format!(
            "the guard of transition \"Other\" is named \"share\", as a function of the binding \
             function of transition \"Merge\" is, but is another function{ending}"
        ),
        "a guard named as a binding function"
    );

    // One function whose answer is of the arcs the other way round is two.
    type Two<'a> = Option<(Vec<&'a u32>, Vec<&'a u32>)>;
    fn both<'a>(a: Candidates<'a, u32>, b: Candidates<'a, u32>) -> Two<'a> {
        Some((a.to_vec(), b.to_vec()))
    }
    let mut b = NetBuilder::new();
    let left = b.place::<u32>("Left");
    let right = b.place::<u32>("Right");
    for (transition, gives) in [("Merge", ("a", "b")), ("Other", ("b", "a"))] {
        b.transition(
            transition,
            (
                ResetArc::new(left).named("a"),
                ResetArc::new(right).named("b"),
            ),
            (),
            |_: Vec<Lent<u32>>, _: Vec<Lent<u32>>| (),
        )
        .binding_function(BindingFunction::function("share", ("a", "b"), gives, both));
    }
    assert_eq!(
        duplicate(b.build()),
        format!(
            "the binding function of transition \"Other\" is named \"share\", as a function of the \
             binding function of transition \"Merge\" is, but it gives [\"b\", \"a\"] where that \
             gives [\"a\", \"b\"], and so is another function{ending}"
        )
    );
}
