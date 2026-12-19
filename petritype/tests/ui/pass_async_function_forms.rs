//! An async function takes every input a function on a thread takes, each
//! owned: `Loan<T>` for a take, `ReadLoan<T>` for a read, a list of either
//! where a function on a thread is handed a list, a parameter's clone and
//! its firing; it returns any output form, or a `Result` of one, with an
//! output distribution function after it or not; and any arity.

use petritype::{
    AskFiring, Distribution, FiringInfo, Loan, NetBuilder, OutputDistribution, Param, PassOnAll,
    ReadArc, ReadLoan, ResetArc, SurveyArc, TakeArc,
};

#[derive(Debug)]
struct Broken;

impl std::fmt::Display for Broken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("broken")
    }
}

impl std::error::Error for Broken {}

fn main() {
    let mut b = NetBuilder::new();
    let one = b.place::<u32>("One");
    let pairs = b.place::<u32>("Pairs");
    let all = b.place::<u32>("All");
    let config = b.place::<u32>("Config");
    let survey = b.place::<u32>("Survey");
    let lists = b.place::<u32>("Lists");
    let out = b.place::<u32>("Out");
    let passed = b.place::<u32>("Passed");
    b.param("rate", 3_u32);

    b.transition_async(
        "Every input",
        (
            TakeArc::new(one).named("one"),
            TakeArc::new(pairs).list_of(2).named("pairs"),
            ResetArc::new(all).named("all"),
            ReadArc::new(config).named("config"),
            SurveyArc::new(survey).named("survey"),
            ReadArc::new(lists).list_of(2).named("lists"),
            Param::<u32>::named("rate"),
            AskFiring,
        ),
        (out.named("out"), passed.named("passed").passing_on("pairs").count(2)),
        |one: Loan<u32>,
         pairs: Vec<Loan<u32>>,
         all: Vec<Loan<u32>>,
         config: ReadLoan<u32>,
         survey: Vec<ReadLoan<u32>>,
         lists: Vec<ReadLoan<u32>>,
         rate: u32,
         firing: FiringInfo| async move {
            let sum = *one + all.len() as u32 + *config + survey.len() as u32 + lists.len() as u32;
            let _ = firing.id();
            (sum * rate, pairs.pass_on())
        },
    );

    b.transition_async(
        "None",
        (),
        (),
        || async {},
    );

    b.transition_async(
        "Fails",
        (TakeArc::new(out).named("n"),),
        (passed.named("passed"),),
        |n: Loan<u32>| async move {
            if *n == 0 { Err(Broken) } else { Ok((*n,)) }
        },
    );

    let (low, high) = (out.named("low").at_most(1), one.named("high").at_most(1));
    let (to_low, to_high) = (low.arc_ref(), high.arc_ref());
    b.transition_async(
        "Distributes",
        (TakeArc::new(passed).named("n"),),
        (low, high),
        (|n: Loan<u32>| async move { *n }).output_distribution(move |n: u32| {
            Distribution::new().along(if n < 10 { &to_low } else { &to_high }, n)
        }),
    );

    let low = out.named("low").at_most(1);
    let to_low = low.arc_ref();
    b.transition_async(
        "Distributes or fails",
        (TakeArc::new(config).named("n"),),
        (low,),
        (|n: Loan<u32>| async move { if *n == 0 { Err(Broken) } else { Ok(*n) } })
            .output_distribution(move |n: u32| Distribution::new().along(&to_low, n)),
    );

    b.build().expect("every form builds");
}
