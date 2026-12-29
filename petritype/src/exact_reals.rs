//! JSON text read with each real the `f64` nearest to its text
//! (PROTOCOL.md §2), and `-0` as the whole number 0, which it is in JSON.
//!
//! `serde_json` reads about 8 in 100 reals a last digit off, unless its
//! feature `float_roundtrip` is on, which turns on for every crate of a
//! program at once. Here `serde_json` reads the text as it always does, and
//! only the reals are read again, each from its own characters, by
//! `str::parse`, which is exact. `serde_json` makes a real of `-0` too, to
//! keep its sign, and only its characters tell it from `-0.0`. No feature of
//! `serde_json` is needed, and no other reading changes.

use std::cell::Cell;
use std::fmt;

use serde::de::{DeserializeSeed, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_json::{Error, Map, Number, Value};

/// The value `text` holds, each real in it the `f64` nearest to its text and
/// `-0` the whole number 0: else as `serde_json::from_str` reads it, its
/// refusals included.
///
/// Hidden: for the runner crate, which reads its requests by it.
///
/// # Errors
///
/// `serde_json`'s error for a text that is no JSON value.
#[doc(hidden)]
pub fn json_from_text(text: &str) -> Result<Value, Error> {
    if keeps_the_text_of_numbers() {
        return serde_json::from_str(text);
    }
    let numbers = Numbers {
        text,
        at: Cell::new(0),
        unread: Cell::new(0),
    };
    let mut reader = serde_json::Deserializer::from_str(text);
    let value = Exactly(&numbers).deserialize(&mut reader)?;
    reader.end()?;
    Ok(value)
}

/// Whether some crate of this program has turned on `serde_json`'s
/// `arbitrary_precision`, under which a number is its text, read exactly
/// when it is asked for, and reaches a visitor as a map.
fn keeps_the_text_of_numbers() -> bool {
    serde_json::from_str::<Number>("1.50").is_ok_and(|kept| kept.to_string() == "1.50")
}

/// The numbers of a JSON text, found again in the order they stand there,
/// which is the order a reader meets them in.
struct Numbers<'t> {
    text: &'t str,
    /// The byte the search has come to, outside any string.
    at: Cell<usize>,
    /// How many numbers the reader has met past there and has no need of.
    unread: Cell<usize>,
}

impl<'t> Numbers<'t> {
    /// The reader met a whole number, which needs no second reading.
    fn passed(&self) {
        self.unread.set(self.unread.get() + 1);
    }

    /// The number the reader just met and took for a real, from its own
    /// characters: a whole number where they are `-0`, which the reader
    /// makes a real to keep the sign.
    fn read(&self) -> Option<Number> {
        for _ in 0..self.unread.take() {
            self.next()?;
        }
        match self.next()? {
            "-0" => Some(Number::from(0)),
            real => Number::from_f64(real.parse().ok()?),
        }
    }

    /// The characters of the next number.
    fn next(&self) -> Option<&'t str> {
        let bytes = self.text.as_bytes();
        let mut at = self.at.get();
        loop {
            match bytes.get(at)? {
                b'"' => at = after_string(bytes, at + 1)?,
                b'-' | b'0'..=b'9' => break,
                _ => at += 1,
            }
        }
        let of_a_number =
            |byte: &u8| matches!(byte, b'+' | b'-' | b'.' | b'e' | b'E' | b'0'..=b'9');
        let length = bytes[at..].iter().take_while(|byte| of_a_number(byte));
        let end = at + length.count();
        self.at.set(end);
        self.text.get(at..end)
    }
}

/// The byte after the closing quote of the string whose characters begin at
/// `at`.
fn after_string(bytes: &[u8], mut at: usize) -> Option<usize> {
    loop {
        match bytes.get(at)? {
            b'"' => return Some(at + 1),
            b'\\' => at += 2,
            _ => at += 1,
        }
    }
}

/// Reads a [`Value`] as its own `Deserialize` does, but for its reals.
#[derive(Clone, Copy)]
struct Exactly<'a, 't>(&'a Numbers<'t>);

impl<'de> DeserializeSeed<'de> for Exactly<'_, '_> {
    type Value = Value;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Value, D::Error> {
        deserializer.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for Exactly<'_, '_> {
    type Value = Value;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("any valid JSON value")
    }

    fn visit_unit<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_bool<E>(self, value: bool) -> Result<Value, E> {
        Ok(Value::Bool(value))
    }

    fn visit_i64<E>(self, number: i64) -> Result<Value, E> {
        self.0.passed();
        Ok(Value::from(number))
    }

    fn visit_u64<E>(self, number: u64) -> Result<Value, E> {
        self.0.passed();
        Ok(Value::from(number))
    }

    fn visit_f64<E: serde::de::Error>(self, _: f64) -> Result<Value, E> {
        (self.0.read().map(Value::Number)).ok_or_else(|| E::custom("number out of range"))
    }

    fn visit_str<E>(self, text: &str) -> Result<Value, E> {
        Ok(Value::from(text))
    }

    fn visit_string<E>(self, text: String) -> Result<Value, E> {
        Ok(Value::String(text))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut items: A) -> Result<Value, A::Error> {
        let mut read = Vec::new();
        while let Some(item) = items.next_element_seed(self)? {
            read.push(item);
        }
        Ok(Value::Array(read))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut fields: A) -> Result<Value, A::Error> {
        let mut read = Map::new();
        while let Some(name) = fields.next_key()? {
            read.insert(name, fields.next_value_seed(self)?);
        }
        Ok(Value::Object(read))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// Reads `text` and tells its real, to the bit.
    #[track_caller]
    fn real(text: &str) -> u64 {
        let read = json_from_text(text).expect(text);
        read.as_f64().expect(text).to_bits()
    }

    #[test]
    fn a_real_is_the_nearest_to_its_text() {
        let read = json_from_text("1.1102230246251565e-16").expect("a real");
        assert_eq!(read, json!(1.1102230246251565e-16));
    }

    /// Reals of every size, and as many from 0 to 10, by a generator with a
    /// fixed start.
    #[test]
    fn no_real_is_a_last_digit_off() {
        let mut bits = 0x9E37_79B9_7F4A_7C15_u64;
        let mut next = || {
            bits ^= bits << 13;
            bits ^= bits >> 7;
            bits ^= bits << 17;
            bits
        };
        let mut tried = 0;
        while tried < 20_000 {
            let any = f64::from_bits(next());
            let small = (next() >> 11) as f64 / (1_u64 << 53) as f64 * 10.0;
            for real_number in [any, small] {
                if real_number.is_finite() {
                    let text = format!("{real_number:?}");
                    assert_eq!(real(&text), real_number.to_bits(), "{text}");
                    tried += 1;
                }
            }
        }
    }

    #[test]
    fn a_real_is_the_same_however_it_is_spelt() {
        for texts in [
            ["2.0", "2e0", "0.2E+1", "20e-1"],
            ["1e-7", "1e-07", "0.0000001", "1E-0007"],
            [
                "123456789012345680000",
                "1.2345678901234568e+20",
                "123456789012345680000.0",
                "12345678901234568e4",
            ],
        ] {
            let nearest: f64 = texts[1].parse().expect("a real");
            for text in texts {
                assert_eq!(real(text), nearest.to_bits(), "{text}");
            }
        }
    }

    /// Each real is matched to its own characters, whatever numbers, texts
    /// and names stand before it.
    #[test]
    fn a_real_is_found_among_everything_else() {
        let text = r#" {"a 1.5 \" 2.5": [1, -2, 18446744073709551615, "3.5", "\\", 1.7546217903306627],
            "\\\"": {"deep": [[[1.7546217903306627e0]], true, null]},
            "same": 0.5, "same": -1.7546217903306627, "last": [6, 1e23, 7]} "#;
        let off = 1.7546217903306627;
        assert_eq!(
            json_from_text(text).expect("JSON"),
            json!({"a 1.5 \" 2.5": [1, -2, u64::MAX, "3.5", "\\", off],
                   "\\\"": {"deep": [[[off]], true, null]},
                   "same": -off, "last": [6, 1e23, 7]})
        );
    }

    /// A 0 with a sign and no fraction is a whole number, as `0` is; one with
    /// a fraction or an exponent is a real with its sign.
    #[test]
    fn minus_0_is_the_whole_number_0() {
        let text = r#"{"-0": [-0, "-0", 0.5, -0, -0.0, -0e0, -0E+1, 7]}"#;
        let read = json_from_text(text).expect("JSON");
        assert_eq!(read["-0"][0], json!(0));
        assert_eq!(read["-0"][0].as_u64(), Some(0));
        assert_eq!(
            read.to_string(),
            r#"{"-0":[0,"-0",0.5,0,-0.0,-0.0,-0.0,7]}"#
        );
        assert_eq!(json_from_text("-0").expect("JSON"), json!(0));
    }

    /// Each other number stays what `serde_json` makes of it.
    #[test]
    fn everything_else_is_read_as_serde_json_reads_it() {
        let deep = |levels: usize| format!("{}1.5{}", "[".repeat(levels), "]".repeat(levels));
        let (deepest, too_deep) = (deep(127), deep(128));
        for text in [
            "0",
            "-0.0",
            "-0e0",
            "-9223372036854775808",
            "18446744073709551616",
            "null",
            "\"\\u00e9 \\ud83d\\ude00\"",
            "[]",
            "{}",
            "{\"a\": {}, \"b\": []}",
            &deepest,
            &too_deep,
            "",
            " ",
            "-",
            "1.",
            "01",
            "1e400",
            "1.7976931348623159e308",
            "[1.5,",
            "[1.5 2]",
            "1.5 2",
            "{\"a\": 1.5",
            "{\"a\" 1.5}",
            "{1.5: 1}",
            "\"\\ud800\"",
            "\"a",
            "NaN",
            "tru",
        ] {
            let said = |read: Result<Value, Error>| match read {
                Ok(value) => format!("{value:?}"),
                Err(refused) => format!("{refused} {:?}", refused.classify()),
            };
            let theirs = said(serde_json::from_str(text));
            assert_eq!(said(json_from_text(text)), theirs, "{text}");
        }
    }
}
