//! What the guards, priority functions, binding functions and selector of a
//! net answered, for one piece of work: each is asked once there of what it is
//! handed, whichever transition asks, and however often a change marked that
//! transition since (`rules/nets-and-tokens.md` 14).
//!
//! Two askings are one question ([`Question`]) where they ask
//! one function ([`FunctionId`]) and hand it the same: under each name the
//! same tokens, known by their ids and the net that holds them, a level of
//! the same figures, the same parameter, or, to a selector, the same
//! transitions. An answer is kept with the net
//! whose transitions ask. It goes once the piece of work does
//! ([`Work`](crate::clock::Work)), and before that where a change reaches
//! what the function was handed: a token replaced, a net it carries
//! changed, a parameter set. A failure is kept as an answer is, by its
//! words, and met again without asking. Each transition judges an answer
//! for itself: whether a priority is a finite number, and whether the
//! tokens a binding function gives an arc are what the arc takes.
//!
//! The notes of a transition's working-out
//! ([`Notes`](crate::search::Notes)) are read first, and go as a change
//! marks the transition. A filter's answers are kept by the token
//! ([`filter_answers`](crate::filter_answers)).

use std::collections::HashMap;
use std::ops::RangeInclusive;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::{Mutex, MutexGuard, PoisonError};

use crate::error::Panicked;
use crate::filter::FunctionId;
use crate::ids::{PlaceId, TokenId, TransitionId};
use crate::quantity_place::AnyAmount;

/// What a function is asked: which function, and what it is handed, in the
/// order of its arguments.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct Question {
    pub(crate) function: FunctionId,
    pub(crate) handed: Vec<Part>,
    /// For a binding function, which of its arguments each element of its
    /// answer gives tokens of, by position, the largest number of all for one
    /// that gives an amount; empty for any other.
    pub(crate) gives: Vec<usize>,
}

/// One argument of a question. Whether a function is handed a token, a list
/// or candidates is its own type's to say, so the tokens alone tell.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum Part {
    /// The tokens of an arc, oldest first, by their ids in the net that
    /// holds them: this one, or the subnet at the place given, for an arc
    /// on a window.
    Tokens(Option<PlaceId>, Vec<TokenId>),
    /// The figures of a place's level, whichever place's.
    Level(crate::Level<i64>),
    /// The limits of an arc a binding function decides, its least and its
    /// most: the same function is asked again where these differ.
    Limits(u32, Option<u32>),
    /// What is handed for an arc of an amount, by its figures.
    Amount(Box<[u64; 15]>),
    /// A parameter of the net, by its name, as it stands.
    Param(String),
    /// The transitions a selector is offered.
    Offered(Vec<TransitionId>),
}

/// What a binding function gives: `None` where nothing can move, else what it
/// answered for each name it gives, in the order of its gives.
pub(crate) type Given = Option<Vec<GivenPart>>;

/// What a binding function answered for one name it gives.
#[derive(Debug, Clone)]
pub(crate) enum GivenPart {
    /// For an arc, each token by its position among the candidates of that arc;
    /// `None` in its place for a token that is not one of them, or was answered
    /// already.
    Tokens(Vec<Option<usize>>),
    /// For an amount, the number: read once such amounts are moved.
    #[allow(dead_code)]
    Amount(AnyAmount),
}

/// What the functions of one kind answered: the answer to a question, or
/// the words of the panic it failed with.
type Table<A> = HashMap<Question, Result<A, String>>;

#[derive(Debug, Default)]
pub(crate) struct Answers {
    /// The last piece of work a function was asked in: all that is kept
    /// holds where it does.
    work: u64,
    guards: Table<bool>,
    priorities: Table<f64>,
    bindings: Table<Given>,
    selections: Table<Option<TransitionId>>,
}

impl Answers {
    /// Keeps the answers to the questions `keep` says yes to, and no other.
    fn retain(&mut self, keep: impl Fn(&Question) -> bool) {
        self.guards.retain(|question, _| keep(question));
        self.priorities.retain(|question, _| keep(question));
        self.bindings.retain(|question, _| keep(question));
        self.selections.retain(|question, _| keep(question));
    }
}

/// A kind of function whose answers are kept, by the type of its answer.
pub(crate) trait Answered: Clone {
    fn table(answers: &mut Answers) -> &mut Table<Self>;
}

impl Answered for bool {
    fn table(answers: &mut Answers) -> &mut Table<bool> {
        &mut answers.guards
    }
}

impl Answered for f64 {
    fn table(answers: &mut Answers) -> &mut Table<f64> {
        &mut answers.priorities
    }
}

impl Answered for Given {
    fn table(answers: &mut Answers) -> &mut Table<Given> {
        &mut answers.bindings
    }
}

impl Answered for Option<TransitionId> {
    fn table(answers: &mut Answers) -> &mut Table<Option<TransitionId>> {
        &mut answers.selections
    }
}

/// The answers kept with one net.
#[derive(Debug, Default)]
pub(crate) struct SharedAnswers {
    answers: Mutex<Answers>,
}

impl SharedAnswers {
    fn lock(&self) -> MutexGuard<'_, Answers> {
        self.answers.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What `function` answers to the question of what `handed` says, with
    /// its gives: what it answered in the pieces of work `works`, whose
    /// answers hold now, to whichever transition asked, or what `ask`, which
    /// asks it, answers, kept from here. What it failed with before goes on
    /// again, as a panic with the same words. Outside any piece of work,
    /// `None`, it is asked and nothing is kept.
    pub(crate) fn once<A: Answered>(
        &self,
        function: FunctionId,
        works: Option<&RangeInclusive<u64>>,
        handed: impl FnOnce() -> (Vec<Part>, Vec<usize>),
        ask: impl FnOnce() -> A,
    ) -> A {
        let Some(works) = works else {
            return ask();
        };
        let (handed, gives) = handed();
        let question = Question {
            function,
            handed,
            gives,
        };
        let kept = {
            let mut answers = self.lock();
            if !works.contains(&answers.work) {
                answers.retain(|_| false);
            }
            answers.work = *works.end();
            A::table(&mut answers).get(&question).cloned()
        };
        match kept {
            Some(Ok(answer)) => return answer,
            Some(Err(words)) => resume_unwind(Box::new(words)),
            None => {}
        }
        // Asked without the lock, so that a function that panics leaves
        // nothing half kept.
        let asked = catch_unwind(AssertUnwindSafe(ask));
        let answer = match &asked {
            Ok(answer) => Ok(answer.clone()),
            Err(payload) => Err(Panicked::of_payload(&**payload).message),
        };
        A::table(&mut self.lock()).insert(question, answer);
        asked.unwrap_or_else(|payload| resume_unwind(payload))
    }

    /// Forgets what was answered of `token`, which a change reached, of the
    /// net itself or of the subnet at `subnet`.
    pub(crate) fn forget(&mut self, subnet: Option<PlaceId>, token: TokenId) {
        self.answers_mut().retain(|question| {
            !question.handed.iter().any(|part| {
                matches!(part, Part::Tokens(of, tokens) if *of == subnet && tokens.contains(&token))
            })
        });
    }

    /// Forgets what was answered of the parameter `name`, which was set.
    pub(crate) fn forget_param(&mut self, name: &str) {
        self.answers_mut().retain(|question| {
            !question
                .handed
                .iter()
                .any(|part| matches!(part, Part::Param(read) if read == name))
        });
    }

    /// Forgets everything: the net goes by another clock, which counts its
    /// pieces of work afresh, or its tokens are loaded.
    pub(crate) fn clear(&self) {
        *self.lock() = Answers::default();
    }

    fn answers_mut(&mut self) -> &mut Answers {
        self.answers
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner)
    }
}
