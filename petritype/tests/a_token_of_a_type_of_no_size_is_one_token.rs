//! A token of a type of no size, `()` say, is a token of its own, told from
//! every other as one of a type that has a size is: a binding function gives
//! two of them to two arcs on one place, or both to one arc, and one given
//! to two arcs, or twice to one, is refused (`rules/enabling.md` 19). One
//! value put twice is two tokens likewise.

use std::fmt::Debug;
use std::panic::{AssertUnwindSafe, catch_unwind};

use petritype::{
    BindingFunction, Candidates, Filter, Lent, Net, NetBuilder, PlaceId, ResetArc, TakeArc, TokenId,
};

/// A closure as a binding function that decides two arcs.
fn deciding_two<T, F>(f: F) -> F
where
    F: for<'a> Fn(Candidates<'a, T>, Candidates<'a, T>) -> Option<(Vec<&'a T>, Vec<&'a T>)>,
{
    f
}

/// The ids of the tokens of `place`, oldest first.
fn ids(net: &Net, place: PlaceId) -> Vec<TokenId> {
    net.tokens(place).map(|(token, _)| token).collect()
}

/// `T` moves one token of `S`, which holds two, along `a` into `A` and one
/// along `b` into `B`; its binding function answers for each arc the
/// candidates `a` and `b` number. Which token went where, each by its place
/// in `S`, or the words it failed with.
fn moved<T>(tokens: [T; 2], a: &'static [usize], b: &'static [usize]) -> Result<[usize; 2], String>
where
    T: Debug + Clone + Send + Sync + 'static,
{
    let mut net = NetBuilder::new();
    let s = net.place::<T>("S");
    let into = [net.place::<T>("A"), net.place::<T>("B")];
    net.seed(s, tokens);
    net.transition(
        "T",
        (TakeArc::new(s).named("a"), TakeArc::new(s).named("b")),
        (
            into[0].named("into_a").passing_on("a"),
            into[1].named("into_b").passing_on("b"),
        ),
        |a: Lent<T>, b: Lent<T>| (a.pass_on(), b.pass_on()),
    )
    .inline()
    .binding_function(BindingFunction::function(
        "picks",
        ("a", "b"),
        ("a", "b"),
        deciding_two::<T, _>(move |of_a, of_b| {
            Some((
                a.iter().map(|&at| of_a[at]).collect(),
                b.iter().map(|&at| of_b[at]).collect(),
            ))
        }),
    ));
    let mut net = net.build().expect("the net builds");
    net.check_kept_answers(false);
    let before = ids(&net, s.id());
    catch_unwind(AssertUnwindSafe(|| net.fire(None)))
        .map(|fired| {
            fired.expect("not refused").expect("T is firable");
            into.map(|place| {
                let [token] = ids(&net, place.id())[..] else {
                    panic!("one token in each place");
                };
                let at = before.iter().position(|each| *each == token);
                at.expect("a token passed on keeps its id")
            })
        })
        .map_err(|words| *words.downcast::<String>().expect("words"))
}

#[test]
fn two_of_them_go_to_two_arcs_on_one_place() {
    for (a, b, expected) in [(&[0][..], &[1][..], [0, 1]), (&[1], &[0], [1, 0])] {
        assert_eq!(moved([(), ()], a, b), Ok(expected));
        assert_eq!(moved([7_u32, 7], a, b), Ok(expected), "as of a sized type");
    }
}

#[test]
fn one_given_to_two_arcs_or_twice_is_refused() {
    for (a, b, words) in [
        (&[0][..], &[0][..], "answered one token for two arcs"),
        (&[1, 1], &[0], "or one token twice"),
    ] {
        for refused in [moved([(), ()], a, b), moved([7_u32, 7], a, b)] {
            let refused = refused.expect_err("no lawful answer");
            assert!(refused.contains(words), "{refused}");
        }
    }
}

/// One value put twice is two tokens, each changed for itself: `Old`, and
/// the copy put after it, `New`. `b`, whose filter accepts one of the two,
/// is given that one and `a` the other, whichever arc is declared first. In
/// Python one object may stand for both, and the answer is then read arc by
/// arc (`rules/in-python.md` 25).
#[test]
fn a_value_put_twice_is_two_tokens_whichever_arc_is_declared_first() {
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Grade {
        Old,
        New,
    }
    fn one_each<'a>(
        any: Candidates<'a, Grade>,
        of_grade: Candidates<'a, Grade>,
    ) -> Option<(Vec<&'a Grade>, Vec<&'a Grade>)> {
        let accepted = *of_grade.first()?;
        let other = any.iter().find(|each| **each != accepted)?;
        Some((vec![other], vec![accepted]))
    }
    for wanted in [Grade::Old, Grade::New] {
        for any_first in [true, false] {
            let mut b = NetBuilder::new();
            let s = b.place::<Grade>("S");
            b.seed(s, [Grade::Old, Grade::New]);
            let filter = Filter::function("of_grade", move |grade: &Grade| *grade == wanted);
            let any = TakeArc::new(s).named("a");
            let of_grade = TakeArc::new(s).filter(filter).named("b");
            let arcs = if any_first {
                (any, of_grade)
            } else {
                (of_grade, any)
            };
            b.transition("T", arcs, (), |_: Lent<Grade>, _: Lent<Grade>| ())
                .inline()
                .binding_function(BindingFunction::function(
                    "one_each",
                    ("a", "b"),
                    ("a", "b"),
                    one_each,
                ));
            let mut net = b.build().expect("the net builds");
            net.fire(None).expect("not refused").expect("T is firable");
            assert_eq!(net.count(s.id()), 0, "{wanted:?}, a first: {any_first}");
        }
    }
}

/// One arc is given both, by a binding function and by a filter over all.
#[test]
fn both_go_to_one_arc() {
    fn all(xs: Candidates<'_, ()>) -> Option<(Vec<&()>,)> {
        Some((xs.to_vec(),))
    }
    for filtered in [false, true] {
        let mut b = NetBuilder::new();
        let s = b.place::<()>("S");
        b.seed(s, [(), (), ()]);
        let mut arc = ResetArc::new(s);
        if filtered {
            arc = arc.filter_all("every", |xs: &[&()]| -> Vec<&()> { Vec::from(xs) });
        }
        let mut t = b.transition("T", (arc.named("xs"),), (), |xs: Vec<Lent<()>>| {
            assert_eq!(xs.len(), 3);
        });
        t.inline();
        if !filtered {
            t.binding_function(BindingFunction::function("all", ("xs",), ("xs",), all));
        }
        let mut net = b.build().expect("the net builds");
        net.fire(None).expect("not refused").expect("T is firable");
        assert_eq!(net.count(s.id()), 0);
    }
}
