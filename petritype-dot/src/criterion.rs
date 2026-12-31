//! What a drawing writes of a completion criterion, and of its filter, as the Python
//! renderer writes both.

use petritype::{Comparison, CompletionCriterion, Filter, KeyValue, Operand, text_of_a_real};

/// What `criterion` declares, as the label of the place it names writes it:
/// `completed: at least 4`, with both limits `completed: at least 2, at most 5`, and
/// with a filter `completed: at most 0 where mark = "lost"`.
pub(crate) fn line(criterion: &CompletionCriterion) -> String {
    let limits = [
        ("at least", criterion.at_least),
        ("at most", criterion.at_most),
    ];
    let limits: Vec<String> = limits
        .into_iter()
        .filter_map(|(words, limit)| Some(format!("{words} {}", limit?)))
        .collect();
    let filter = criterion.filter.as_ref();
    let filter = filter.map_or_else(String::new, |filter| format!(" where {}", words(filter)));
    format!("completed: {}{filter}", limits.join(", "))
}

/// A filter as a reader writes one: a comparison as `weight > 20.5` or, with a net
/// parameter, `weight > $limit`, a value as JSON writes it; `zone in {7, 9}`;
/// `courier absent` and `courier present`; a designer's filter by its name; and
/// `all_of` as its filters joined by `and`, an inner one in round brackets.
fn words(filter: &Filter) -> String {
    match filter {
        Filter::Compare {
            key,
            comparison,
            operand,
        } => {
            let sign = match comparison {
                Comparison::Equal => "=",
                Comparison::NotEqual => "!=",
                Comparison::LessThan => "<",
                Comparison::AtMost => "<=",
                Comparison::GreaterThan => ">",
                Comparison::AtLeast => ">=",
                // One this version does not know, by its name.
                other => other.name(),
            };
            let against = match operand {
                Operand::Value(value) => spelt(value),
                Operand::Parameter(name) => format!("${name}"),
            };
            format!("{key} {sign} {against}")
        }
        Filter::OneOf { key, values } => {
            let values: Vec<String> = values.iter().map(spelt).collect();
            format!("{key} in {{{}}}", values.join(", "))
        }
        Filter::Absent { key } => format!("{key} absent"),
        Filter::Present { key } => format!("{key} present"),
        Filter::AllOf { filters } => {
            let each = |filter: &Filter| match filter {
                Filter::AllOf { .. } => format!("({})", words(filter)),
                _ => words(filter),
            };
            let filters: Vec<String> = filters.iter().map(each).collect();
            filters.join(" and ")
        }
        _ => filter.name().to_owned(),
    }
}

/// A key's value as JSON writes it, so that a string is told from a number.
fn spelt(value: &KeyValue) -> String {
    let KeyValue::Str(text) = value else {
        return match value {
            KeyValue::Float(real) => text_of_a_real(*real),
            other => other.to_string(),
        };
    };
    let mut out = String::from('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            ch if ch < ' ' => out.push_str(&format!("\\u{:04x}", u32::from(ch))),
            ch => out.push(ch),
        }
    }
    out.push('"');
    out
}
