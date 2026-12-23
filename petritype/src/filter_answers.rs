//! What the designer's filters answered about the tokens a net holds, for
//! one piece of work: each function is asked once there of one token, and
//! a filter over all once of the same tokens, whichever arcs, transitions
//! or nets carry it (`rules/nets-and-tokens.md` 14).
//!
//! An answer is kept with the net that holds the token, under the token's
//! id, so a net around that asks through a window reads it too, and it
//! stands wherever the token moves within its net. It goes once the piece
//! of work does ([`Work`](crate::clock::Work)), and before that where a
//! change reaches the token: its value replaced, or a net it carries
//! changed ([`FilterAnswers::forget`]). A failure is kept as an answer is,
//! by its words, and met again without asking. The notes of a transition's
//! working-out ([`Notes`](crate::search::Notes)) keep what it asked beside
//! this, for as long as its answer stands.
//!
//! Most of what is kept is never read: a filter that one arc carries is
//! asked again of a token only where its place changes within the piece of
//! work. So a search ([`Asking`]) keeps what it asked in one go, as it
//! ends, in a list, and the list is made a table once another search asks
//! the same function.

use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};
use std::ops::RangeInclusive;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::error::Panicked;
use crate::filter::FunctionId;
use crate::ids::TokenId;

/// Whether a filter accepts each token it was asked of, by the token's id.
type Table = HashMap<TokenId, bool, BuildHasherDefault<IdHasher>>;

/// Hashes a token's id, a number counted up in its net, by one
/// multiplication, which spreads neighbours over the table.
#[derive(Debug, Default)]
struct IdHasher(u64);

impl Hasher for IdHasher {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.write_u64(u64::from(byte));
        }
    }

    fn write_u64(&mut self, n: u64) {
        // The golden ratio's fraction, as 64 bits.
        let spread = (self.0 ^ n).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        self.0 = spread ^ (spread >> 32);
    }
}

/// What one filter of one token said.
#[derive(Debug)]
struct OfOne {
    function: FunctionId,
    table: Arc<Table>,
    /// What it said since the table was last read, not in it yet.
    latest: Vec<(TokenId, bool)>,
    /// The tokens it failed of, with the words of its panic.
    failed: Vec<(TokenId, String)>,
}

/// What one filter over all chose of the tokens it was handed: their
/// positions in that list, or the words of its panic.
#[derive(Debug)]
struct OverAll {
    function: FunctionId,
    handed: Vec<TokenId>,
    chose: Result<Vec<usize>, String>,
}

#[derive(Debug, Default)]
struct Answers {
    /// The last piece of work a filter was asked in: all that is kept holds
    /// where it does.
    work: u64,
    of_one: Vec<OfOne>,
    over_all: Vec<OverAll>,
}

impl Answers {
    /// Comes to the last of the pieces of work `works`: what was kept goes,
    /// unless it holds in them.
    fn come_to(&mut self, works: &RangeInclusive<u64>) {
        if !works.contains(&self.work) {
            for of_one in &mut self.of_one {
                of_one.latest.clear();
                of_one.failed.clear();
                if !of_one.table.is_empty() {
                    of_one.table = Arc::default();
                }
            }
            self.over_all.clear();
        }
        self.work = *works.end();
    }

    /// What is kept of the filter `function`.
    fn of(&mut self, function: FunctionId) -> &mut OfOne {
        let of_one = &mut self.of_one;
        let at = of_one
            .iter()
            .position(|of_one| of_one.function == function)
            .unwrap_or_else(|| {
                of_one.push(OfOne {
                    function,
                    table: Arc::default(),
                    latest: Vec::new(),
                    failed: Vec::new(),
                });
                of_one.len() - 1
            });
        &mut of_one[at]
    }
}

/// The answers kept with one net.
#[derive(Debug, Default)]
pub(crate) struct FilterAnswers(Mutex<Answers>);

impl FilterAnswers {
    fn lock(&self) -> MutexGuard<'_, Answers> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The positions among `tokens` that the filter over all `function`
    /// chooses: what it chose of them in the pieces of work `works`, whose
    /// answers hold now, or what `ask`, which asks it, answers, kept from
    /// here. Outside any piece of work, `None`, it is asked and nothing is
    /// kept.
    pub(crate) fn chosen(
        &self,
        function: FunctionId,
        tokens: impl FnOnce() -> Vec<TokenId>,
        works: Option<&RangeInclusive<u64>>,
        ask: impl FnOnce() -> Vec<usize>,
    ) -> Vec<usize> {
        let Some(works) = works else {
            return ask();
        };
        let handed = tokens();
        let mut answers = self.lock();
        answers.come_to(works);
        let kept = answers
            .over_all
            .iter()
            .find(|each| each.function == function && each.handed == handed)
            .map(|each| each.chose.clone());
        drop(answers);
        match kept {
            Some(Ok(chose)) => return chose,
            Some(Err(words)) => resume_unwind(Box::new(words)),
            None => {}
        }
        let asked = catch_unwind(AssertUnwindSafe(ask));
        let chose = match &asked {
            Ok(chose) => Ok(chose.clone()),
            Err(payload) => Err(Panicked::of_payload(&**payload).message),
        };
        self.lock().over_all.push(OverAll {
            function,
            handed,
            chose,
        });
        asked.unwrap_or_else(|payload| resume_unwind(payload))
    }

    /// Forgets what was said of `token`, which a change reached.
    pub(crate) fn forget(&mut self, token: TokenId) {
        let answers = self.0.get_mut().unwrap_or_else(PoisonError::into_inner);
        for of_one in &mut answers.of_one {
            of_one.latest.retain(|(of, _)| *of != token);
            of_one.failed.retain(|(of, _)| *of != token);
            if of_one.table.contains_key(&token) {
                Arc::make_mut(&mut of_one.table).remove(&token);
            }
        }
        let over_all = &mut answers.over_all;
        over_all.retain(|each| !each.handed.contains(&token));
    }

    /// Forgets everything: the net goes by another clock, which counts its
    /// pieces of work afresh, or its tokens are loaded.
    pub(crate) fn clear(&self) {
        *self.lock() = Answers::default();
    }
}

/// A designer's filter as one search asks it of the tokens of one place:
/// what was said of them before the search, and what it says as the search
/// asks, kept as this is dropped, whatever the search came to.
#[derive(Debug)]
pub(crate) struct Asking<'n> {
    function: FunctionId,
    kept: &'n FilterAnswers,
    /// Whether answers are read and kept: in a piece of work.
    keeps: bool,
    /// What was kept as the search first asked.
    before: Arc<Table>,
    failed_before: Vec<(TokenId, String)>,
    said: Vec<(TokenId, bool)>,
    failed: Option<(TokenId, String)>,
}

impl<'n> Asking<'n> {
    /// The filter `function` asked of tokens whose answers `kept` keeps, in
    /// the last of the pieces of work `works`, whose answers hold now;
    /// outside any, `None`, nothing is read or kept.
    pub(crate) fn new(
        function: FunctionId,
        kept: &'n FilterAnswers,
        works: Option<&RangeInclusive<u64>>,
    ) -> Asking<'n> {
        let mut asking = Asking {
            function,
            kept,
            keeps: works.is_some(),
            before: Arc::default(),
            failed_before: Vec::new(),
            said: Vec::new(),
            failed: None,
        };
        if let Some(works) = works {
            let mut answers = kept.lock();
            answers.come_to(works);
            let of_one = answers.of(function);
            if !of_one.latest.is_empty() {
                Arc::make_mut(&mut of_one.table).extend(of_one.latest.drain(..));
            }
            asking.before = Arc::clone(&of_one.table);
            asking.failed_before.clone_from(&of_one.failed);
            // The list's room, for what this search asks.
            asking.said = std::mem::take(&mut of_one.latest);
        }
        asking
    }

    /// Which function it asks.
    pub(crate) fn function(&self) -> FunctionId {
        self.function
    }

    /// Whether the filter accepts `token`: what it said of it before in the
    /// piece of work, or what `ask`, which asks it, answers. What it failed
    /// with before goes on again, as a panic with the same words.
    pub(crate) fn accepts(&mut self, token: TokenId, ask: impl FnOnce() -> bool) -> bool {
        if !self.keeps {
            return ask();
        }
        if !self.before.is_empty()
            && let Some(&said) = self.before.get(&token)
        {
            return said;
        }
        if let Some((_, words)) = self.failed_before.iter().find(|(of, _)| *of == token) {
            resume_unwind(Box::new(words.clone()));
        }
        match catch_unwind(AssertUnwindSafe(ask)) {
            Ok(said) => {
                self.said.push((token, said));
                said
            }
            Err(payload) => {
                self.failed = Some((token, Panicked::of_payload(&*payload).message));
                resume_unwind(payload)
            }
        }
    }
}

impl Drop for Asking<'_> {
    fn drop(&mut self) {
        if !self.keeps {
            return;
        }
        let mut answers = self.kept.lock();
        let of_one = answers.of(self.function);
        if of_one.latest.is_empty() {
            of_one.latest = std::mem::take(&mut self.said);
        } else {
            of_one.latest.append(&mut self.said);
        }
        of_one.failed.extend(self.failed.take());
    }
}
