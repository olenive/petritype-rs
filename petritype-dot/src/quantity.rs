//! The drawing of a quantitative place: what its label says of its number,
//! and how full it is drawn, as the Python renderer draws both.

use petritype::{
    AmountArcDoes, AmountArcInfo, AnyAmount, AnyLevel, BindingBound, Level, text_of_a_real,
};

/// What a quantitative place's label says under its name, a line each: its
/// kind, `whole` or `real`; with `limits`, `capacity 2.0` and `keeps 0.5`, each
/// only where declared, and `absolute tolerance 0.01` and
/// `relative tolerance 1e-06`, each only where it is other than its default; `criteria`, the
/// lines of the completion criteria on it; and with `number`, the number present, or, at a
/// place with a capacity where firings hold some out or have room coming,
/// `1.2 here, 0.5 out, 0.3 coming`, a part that is 0 left out.
pub(crate) fn lines(
    level: &AnyLevel,
    limits: bool,
    criteria: Vec<String>,
    number: bool,
) -> Vec<String> {
    match level {
        AnyLevel::Whole(level) => {
            let text = |number: i64| number.to_string();
            lines_of(
                "whole",
                level,
                0,
                text,
                (limits, number),
                (Vec::new(), criteria),
            )
        }
        AnyLevel::Real(level) => {
            let (tolerances, shown) = (tolerances(level), (limits, number));
            lines_of(
                "real",
                level,
                0.0,
                text_of_a_real,
                shown,
                (tolerances, criteria),
            )
        }
    }
}

/// Each tolerance of a real place that is other than its default, in a line of
/// its own.
fn tolerances(level: &Level<f64>) -> Vec<String> {
    let default = Level::of(0.0).build();
    let default = default.expect("the level of a place that declares nothing");
    [
        (
            "absolute",
            level.absolute_tolerance,
            default.absolute_tolerance,
        ),
        (
            "relative",
            level.relative_tolerance,
            default.relative_tolerance,
        ),
    ]
    .into_iter()
    .filter(|(_, tolerance, default)| tolerance != default)
    .filter_map(|(called, tolerance, _)| {
        Some(format!("{called} tolerance {}", text_of_a_real(tolerance?)))
    })
    .collect()
}

fn lines_of<Q: Copy + PartialEq>(
    kind: &str,
    level: &Level<Q>,
    zero: Q,
    text: impl Fn(Q) -> String,
    (limits, number): (bool, bool),
    (tolerances, criteria): (Vec<String>, Vec<String>),
) -> Vec<String> {
    let mut lines = vec![kind.to_owned()];
    if limits {
        if let Some(capacity) = level.capacity {
            lines.push(format!("capacity {}", text(capacity)));
        }
        if level.minimum != zero {
            lines.push(format!("keeps {}", text(level.minimum)));
        }
        lines.extend(tolerances);
    }
    lines.extend(criteria);
    if number {
        let held = level.out != zero || level.coming != zero;
        lines.push(if level.capacity.is_some() && held {
            [
                (level.amount, "here"),
                (level.out, "out"),
                (level.coming, "coming"),
            ]
            .into_iter()
            .filter(|(figure, _)| *figure != zero)
            .map(|(figure, part)| format!("{} {part}", text(figure)))
            .collect::<Vec<_>>()
            .join(", ")
        } else {
            text(level.amount)
        });
    }
    lines
}

/// How full the place is drawn, as the attributes of its node: what is
/// present less the minimum, over the capacity less the minimum, within 0
/// and 1, and full where the two limits are one. Two colours split at that
/// part, the blue below; one colour where it is empty or full, and white
/// without a capacity. A part too small to see, or too near full, is drawn a
/// thousandth from the end, so that only an empty place is drawn empty.
pub(crate) fn fill(level: &AnyLevel) -> String {
    let (present, minimum, capacity) = match level {
        AnyLevel::Whole(level) => (
            Exact::of_whole(level.amount),
            Exact::of_whole(level.minimum),
            level.capacity.map(Exact::of_whole),
        ),
        AnyLevel::Real(level) => (
            Exact::of_real(level.amount),
            Exact::of_real(level.minimum),
            level.capacity.map(Exact::of_real),
        ),
    };
    let Some(capacity) = capacity else {
        return "fillcolor=white".to_owned();
    };
    let (above, height) = (present.less(minimum), capacity.less(minimum));
    if capacity.less(present).is_at_most_0() || height.is_at_most_0() {
        return "fillcolor=deepskyblue".to_owned();
    }
    if above.is_at_most_0() {
        return "fillcolor=white".to_owned();
    }
    // To three places, a half to the even one, as Python's `round` has it.
    let part: f64 = format!("{:.3}", above.over(height))
        .parse()
        .expect("a number to three places");
    let part = part.clamp(0.001, 0.999);
    format!("fillcolor=\"deepskyblue;{part}:white\", gradientangle=90")
}

/// A number as the sum of two reals, the second what the first leaves out:
/// enough for a difference of two whole numbers, or of two reals, exactly.
/// The Python renderer reckons the part a place is filled to in exact
/// fractions, and the two draw it alike to the last place.
#[derive(Debug, Clone, Copy)]
struct Exact {
    high: f64,
    low: f64,
}

impl Exact {
    fn of_whole(whole: i64) -> Exact {
        let high = whole as f64;
        // `high` is a whole number no further from 0 than 2^63.
        let low = (i128::from(whole) - high as i128) as f64;
        Exact { high, low }
    }

    /// A quarter of `real`, as every real here is taken, so that no
    /// difference passes the range. A number so small that a quarter of it
    /// rounds is one that no part drawn to three places shows.
    fn of_real(real: f64) -> Exact {
        Exact {
            high: real / 4.0,
            low: 0.0,
        }
    }

    /// `self` less `other`: each sum of two reals is taken with what its
    /// rounding leaves out.
    fn less(self, other: Exact) -> Exact {
        let (high, left) = sum(self.high, -other.high);
        let (high, low) = sum(high, left + (self.low - other.low));
        Exact { high, low }
    }

    fn is_at_most_0(self) -> bool {
        self.high <= 0.0
    }

    /// `self` over `other`, both above 0, to the nearest real.
    fn over(self, other: Exact) -> f64 {
        let near = self.high / other.high;
        // What `near` leaves of `self`, the product taken exactly.
        let left = near.mul_add(-other.high, self.high) + self.low - near * other.low;
        near + left / other.high
    }
}

/// `first` plus `second`, and what that sum's rounding left out.
fn sum(first: f64, second: f64) -> (f64, f64) {
    let sum = first + second;
    let of_second = sum - first;
    let left = (first - (sum - of_second)) + (second - of_second);
    (sum, left)
}

/// The attributes of `arc`, on a quantitative place: the line and the head of an
/// arc of tokens that does the same; and at the place's end its amount, as its
/// place keeps it, left out where it is 1; or, for one that leaves that to the
/// transition function, its least and its most, `0..2`, `0.0..any`, under
/// `rechecked when landing` where a firing is judged by them again as it lands; or,
/// for a survey, a square, filled where it declares a least, which is then always
/// beside it.
pub(crate) fn arc_attrs(arc: &AmountArcInfo, highlight: Option<&str>) -> String {
    let (does, amount) = (arc.does, arc.amount);
    let head = match does {
        AmountArcDoes::Take | AmountArcDoes::Put => None,
        AmountArcDoes::Read | AmountArcDoes::Survey => Some("arrowhead=normal"),
        AmountArcDoes::Inhibit => Some("arrowhead=odot"),
    };
    let mut attrs: Vec<String> = match head {
        None => vec!["color=black".to_owned()],
        Some(head) => ["style=dotted", "color=dimgray", head]
            .map(str::to_owned)
            .to_vec(),
    };
    attrs.push("penwidth=1".to_owned());
    let surveys = does == AmountArcDoes::Survey;
    if surveys {
        let square = if amount.is_some() { "box" } else { "obox" };
        attrs.push("dir=both".to_owned());
        attrs.push(format!("arrowtail={square}"));
    }
    let is_one = |amount: &AnyAmount| match amount {
        AnyAmount::Whole(whole) => *whole == 1,
        AnyAmount::Real(real) => *real == 1.0,
    };
    let end = match does {
        AmountArcDoes::Put => "headlabel",
        _ => "taillabel",
    };
    if let Some(least) = &arc.at_least {
        let most = arc.at_most.as_ref();
        let limited = most.is_some() || !is_nothing(least);
        let most = most.map_or_else(|| "any".to_owned(), crate::bound_words);
        let limits = format!("{}..{most}", crate::bound_words(least));
        // One that a binding function gives goes by its name, and has limits only
        // where the arc declares them.
        let words = match &arc.named {
            None => limits,
            Some(name) if limited => format!("{name} {limits}"),
            Some(name) => name.clone(),
        };
        let words = if arc.recheck_limits_when_landing {
            format!("rechecked when landing\n{words}")
        } else {
            words
        };
        attrs.push(format!("{end}=\"{}\"", crate::escape(&words)));
    } else if let Some(amount) = amount.filter(|amount| surveys || !is_one(amount)) {
        attrs.push(format!("{end}=\"{amount}\""));
    }
    crate::join_attrs(attrs, highlight)
}

/// Whether `least` is a least of 0, as an arc with none has.
fn is_nothing(least: &BindingBound<AnyAmount>) -> bool {
    match least {
        BindingBound::Number(AnyAmount::Whole(least)) => *least == 0,
        BindingBound::Number(AnyAmount::Real(least)) => *least == 0.0,
        BindingBound::Parameter(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn level<Q>(level: Result<Level<Q>, petritype::LevelRefused<Q>>) -> Level<Q>
    where
        petritype::LevelRefused<Q>: std::fmt::Debug,
    {
        level.expect("a level a place has")
    }

    /// The level of a place at rest that holds `amount`.
    fn whole(amount: i64, minimum: i64, capacity: Option<i64>) -> AnyLevel {
        let place = Level::of(amount).minimum(minimum);
        let place = capacity.map_or(place, |capacity| place.capacity(capacity));
        AnyLevel::Whole(level(place.build()))
    }

    fn real(amount: f64, minimum: f64, capacity: Option<f64>) -> AnyLevel {
        let place = Level::of(amount).minimum(minimum);
        let place = capacity.map_or(place, |capacity| place.capacity(capacity));
        AnyLevel::Real(level(place.build()))
    }

    fn part(part: &str) -> String {
        format!("fillcolor=\"deepskyblue;{part}:white\", gradientangle=90")
    }

    #[test]
    fn it_fills_from_its_minimum_to_its_capacity_and_not_without_one() {
        let (blue, white) = ("fillcolor=deepskyblue", "fillcolor=white");
        for (amount, minimum, capacity, expected) in [
            (0.5, 0.0, Some(2.0), part("0.25")),
            (1.0, 0.5, Some(2.0), part("0.333")),
            (-5.0, -15.0, Some(5.0), part("0.5")),
            (1.25, 0.0, Some(4.0), part("0.312")),
            (2.0, 0.0, Some(2.0), blue.to_owned()),
            (0.0, 0.0, Some(2.0), white.to_owned()),
            (0.2, 0.5, Some(2.0), white.to_owned()),
            (1e-9, 0.0, Some(2.0), part("0.001")),
            (1.999_999_9, 0.0, Some(2.0), part("0.999")),
            (3.0, 3.0, Some(3.0), blue.to_owned()),
            (2.0, 3.0, Some(3.0), blue.to_owned()),
            (0.0, -1.7e308, Some(1.7e308), part("0.5")),
            (1.0, 0.0, None, white.to_owned()),
        ] {
            let place = real(amount, minimum, capacity);
            assert_eq!(fill(&place), expected, "{place:?}");
        }
    }

    /// Parts at a half between two thousandths, and where a plain quotient
    /// of rounded differences would fall on the other side: each as Python's
    /// `round(float(Fraction(..) / Fraction(..)), 3)` answers.
    #[test]
    fn a_part_is_rounded_as_python_rounds_it() {
        for (amount, minimum, capacity, expected) in ROUNDED_REALS {
            let place = real(amount, minimum, Some(capacity));
            assert_eq!(fill(&place), part(expected), "{place:?}");
        }
        for (amount, minimum, capacity, expected) in ROUNDED_WHOLES {
            let place = whole(amount, minimum, Some(capacity));
            assert_eq!(fill(&place), part(expected), "{place:?}");
        }
    }

    /// Amount, minimum, capacity and the part.
    const ROUNDED_REALS: [(f64, f64, f64, &str); 16] = [
        (0.0625, 0.0, 1.0, "0.062"),
        (0.1875, 0.0, 1.0, "0.188"),
        (0.0005, 0.0, 1.0, "0.001"),
        (0.0015, 0.0, 1.0, "0.002"),
        (0.0025, 0.0, 1.0, "0.003"),
        (0.4375, 0.0, 1.0, "0.438"),
        (0.0032599999999999908, -0.73, 0.59, "0.555"),
        (0.373675, -0.67, 0.42, "0.958"),
        (0.55406, -0.84, 0.88, "0.81"),
        (0.96049, -0.3, 1.24, "0.819"),
        (0.535385, -0.88, 1.25, "0.664"),
        (0.14540499999999998, -0.56, 0.37, "0.758"),
        (0.600235, -0.5, 0.73, "0.894"),
        (0.22982999999999998, -0.01, 0.57, "0.413"),
        (0.007275000000000002, -0.03, 0.32, "0.106"),
        (1.237525, 0.01, 1.96, "0.63"),
    ];
    const ROUNDED_WHOLES: [(i64, i64, i64, &str); 12] = [
        (1, 0, 2000, "0.001"),
        (3, 0, 2000, "0.002"),
        (5, 0, 2000, "0.003"),
        (-20, -500, 0, "0.96"),
        (
            4786930087127628575,
            -9223372036854775808,
            9223372036854775807,
            "0.759",
        ),
        (
            -7664622162626318772,
            -9223372036854775808,
            9223372036854775807,
            "0.084",
        ),
        (
            -2813128471240706713,
            -9223372036854775808,
            9223372036854775807,
            "0.347",
        ),
        (
            -433498485732174353,
            -9223372036854775808,
            9223372036854775807,
            "0.476",
        ),
        (
            4860717063422466636,
            -9223372036854775808,
            9223372036854775807,
            "0.763",
        ),
        (
            6410243565614069101,
            -9223372036854775808,
            9223372036854775807,
            "0.848",
        ),
        (
            -5174311712675529230,
            -9223372036854775808,
            9223372036854775807,
            "0.22",
        ),
        (
            7498601465962933003,
            -9223372036854775808,
            9223372036854775807,
            "0.906",
        ),
    ];

    #[test]
    fn its_lines_are_its_kind_its_limits_and_its_number() {
        let said = |level: AnyLevel| lines(&level, true, Vec::new(), true).join("\n");
        assert_eq!(
            said(real(1.2, 0.5, Some(2.0))),
            "real\ncapacity 2.0\nkeeps 0.5\n1.2"
        );
        assert_eq!(said(real(1e16, 0.0, None)), "real\n1e+16");
        assert_eq!(
            said(whole(-20, -500, Some(0))),
            "whole\ncapacity 0\nkeeps -500\n-20"
        );
        assert_eq!(said(whole(0, 0, None)), "whole\n0");
    }

    #[test]
    fn what_is_out_and_coming_is_told_at_a_capacity_alone() {
        let last = |level: AnyLevel| lines(&level, true, Vec::new(), true).pop().expect("a line");
        let some_out = Level::of(1.25).out(0.5).capacity(4.0);
        let water = AnyLevel::Real(level(some_out.coming(0.25).build()));
        assert_eq!(last(water), "1.25 here, 0.5 out, 0.25 coming");
        assert_eq!(fill(&water), part("0.312"), "what is present fills it");
        let some_out = AnyLevel::Real(level(some_out.build()));
        assert_eq!(last(some_out), "1.25 here, 0.5 out");
        let stock = Level::of(3).out(2).build();
        assert_eq!(last(AnyLevel::Whole(level(stock))), "3");
    }

    #[test]
    fn its_limits_and_its_number_are_left_out_where_they_are_not_asked_for() {
        let keg = real(1.5, 0.5, Some(2.0));
        assert_eq!(lines(&keg, false, Vec::new(), true), ["real", "1.5"]);
        assert_eq!(
            lines(&keg, true, Vec::new(), false),
            ["real", "capacity 2.0", "keeps 0.5"]
        );
    }
}
