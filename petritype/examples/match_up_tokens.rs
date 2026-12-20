//! Pair strings with the numbers that are their lengths.
//!
//! A port of the Python library's example that matches strings to their
//! lengths.
//!
//! What it demonstrates: a transition that takes *every* token of two places
//! at once ([`ResetArc`] with `at_least(1)`), decides one match, and returns the rest of both
//! lists to where they came from through positional outputs, one element per
//! output arc: a `Vec` along an arc that passes on some of what its reset
//! arc took (`passing_on(..).at_least(0)`), and an `Option` along an arc of
//! none or one (`at_most(1)`).
//!
//! Without a [guard](petritype::TransitionBuilder::guard) that would be a
//! futile cycle: the transition is always enabled while both places hold
//! anything, so it would keep taking the leftovers out and putting them back.
//! The guard, asking for every string and every length the arcs would
//! take, says whether a match is still possible, so the run ends by itself with
//! the unmatched tokens still visible in their places.

use petritype::drivers::{self, Limits, Mode};
use petritype::{BuildError, Guard, Lent, Net, NetBuilder, PassOn, PlaceRef, ResetArc};

/// The net and the handles the example reads back.
struct Matching {
    net: Net,
    strings: PlaceRef<String>,
    lengths: PlaceRef<usize>,
    matched: PlaceRef<(String, usize)>,
}

/// Which string matches which length, by their positions, or neither if
/// none does.
///
/// The domain function, and it knows nothing about places: it looks at what
/// it was given.
fn match_one_string_to_one_length(
    strings: &[&String],
    lengths: &[&usize],
) -> Option<(usize, usize)> {
    strings.iter().enumerate().find_map(|(i, s)| {
        lengths
            .iter()
            .position(|length| s.chars().count() == **length)
            .map(|j| (i, j))
    })
}

/// What `Match Lengths` gives its outputs: the strings and the lengths
/// passed on, and the pair it matched, if any.
type Matched = (
    Vec<PassOn<String>>,
    Vec<PassOn<usize>>,
    Option<(String, usize)>,
);

/// `Match Lengths`'s transition function: the pair the domain function
/// found, a new token built from a copy of the string, and everything else
/// passed on to where it came from.
fn match_lengths(mut strings: Vec<Lent<'_, String>>, mut lengths: Vec<Lent<'_, usize>>) -> Matched {
    let found = {
        let looked: Vec<&String> = strings.iter().map(|s| &**s).collect();
        let measured: Vec<&usize> = lengths.iter().map(|n| &**n).collect();
        match_one_string_to_one_length(&looked, &measured)
    };
    let pair = found.map(|(i, j)| {
        let s = strings.remove(i);
        let length = lengths.remove(j);
        ((*s).clone(), *length)
    });
    let strings = strings.into_iter().map(Lent::pass_on).collect();
    let lengths = lengths.into_iter().map(Lent::pass_on).collect();
    (strings, lengths, pair)
}

/// The guard of `Match Lengths`, asking for every string and every length
/// its arcs would take: whether some string and some length still match.
fn a_match_is_possible(strings: &[&String], lengths: &[&usize]) -> bool {
    strings
        .iter()
        .any(|s| lengths.iter().any(|length| s.chars().count() == **length))
}

/// `Some Strings` and `Some Lengths` feeding one transition that writes back
/// to both of them and to `Matched Pair`.
fn build() -> Result<Matching, BuildError> {
    let mut b = NetBuilder::new();
    let strings = b.place::<String>("Some Strings");
    let lengths = b.place::<usize>("Some Lengths");
    let matched = b.place::<(String, usize)>("Matched Pair");
    b.seed(strings, ["a", "ab", "abc", "abcd"].map(str::to_owned));
    b.seed(lengths, [2, 3, 4, 5, 99]);

    b.transition(
        "Match Lengths",
        (
            ResetArc::new(strings).at_least(1).named("strings"),
            ResetArc::new(lengths).at_least(1).named("lengths"),
        ),
        (
            strings.named("strings").passing_on("strings").at_least(0),
            lengths.named("lengths").passing_on("lengths").at_least(0),
            matched.named("matched").at_most(1),
        ),
        match_lengths,
    )
    .guard(Guard::function(
        "a_match_is_possible",
        ("strings", "lengths"),
        a_match_is_possible,
    ));

    Ok(Matching {
        net: b.build()?,
        strings,
        lengths,
        matched,
    })
}

/// Reads a place back as plain values, oldest first.
fn values<T: Clone + Send + Sync + 'static>(net: &Net, place: PlaceRef<T>) -> Vec<T> {
    net.tokens(place.id())
        .filter_map(|(_, value)| value.downcast_ref::<T>())
        .cloned()
        .collect()
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut matching = build()?;
    let summary = drivers::run(&mut matching.net, Mode::Sequential, Limits::default())?;

    println!("matched:   {:?}", values(&matching.net, matching.matched));
    println!(
        "leftover strings: {:?}",
        values(&matching.net, matching.strings)
    );
    println!(
        "leftover lengths: {:?}",
        values(&matching.net, matching.lengths)
    );
    println!("{} matches made", summary.counts.landed);
    println!("{}", petritype_dot::dot(&matching.net));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{build, match_one_string_to_one_length, values};
    use petritype::drivers::{self, Limits, Mode};

    /// Builds the net and runs it until no match is possible.
    fn run() -> super::Matching {
        let mut matching = build().expect("the net builds");
        let summary = drivers::run(&mut matching.net, Mode::Sequential, Limits::default())
            .expect("nothing fails");
        assert!(summary.quiesced, "the guard stops the futile cycle");
        assert_eq!(summary.counts.landed, 3);
        matching
    }

    #[test]
    fn every_possible_pair_is_matched_in_order() {
        let matching = run();

        assert_eq!(
            values(&matching.net, matching.matched),
            [
                (String::from("ab"), 2),
                (String::from("abc"), 3),
                (String::from("abcd"), 4),
            ],
        );
    }

    #[test]
    fn the_unmatched_tokens_stay_in_their_places() {
        let matching = run();

        assert_eq!(values(&matching.net, matching.strings), [String::from("a")]);
        assert_eq!(values(&matching.net, matching.lengths), [5, 99]);
    }

    #[test]
    fn the_domain_function_finds_nothing_when_nothing_matches() {
        let a = String::from("a");
        assert_eq!(match_one_string_to_one_length(&[&a], &[&5, &99]), None);
        let ab = String::from("ab");
        assert_eq!(
            match_one_string_to_one_length(&[&a, &ab], &[&5, &2]),
            Some((1, 1))
        );
    }

    #[test]
    fn both_inputs_are_drawn_as_reset_arcs() {
        let matching = build().expect("the net builds");
        let text = petritype_dot::dot(&matching.net);

        assert_eq!(text.matches("dir=both, arrowtail=box").count(), 2);
        // Three outputs, each labelled at its head with what it declares:
        // the rest of each list passed on, and none or one pair. Their names
        // the inspector shows, not the drawing.
        let outputs: Vec<&str> = text
            .lines()
            .filter(|line| line.starts_with("  t") && line.contains(" -> p"))
            .collect();
        assert_eq!(
            outputs,
            [
                r#"  t0 -> p0 [color=black, penwidth=1, headlabel="passes on strings\n0..as many as strings"];"#,
                r#"  t0 -> p1 [color=black, penwidth=1, headlabel="passes on lengths\n0..as many as lengths"];"#,
                r#"  t0 -> p2 [color=black, penwidth=1, headlabel="0..1"];"#,
            ]
        );
    }
}
