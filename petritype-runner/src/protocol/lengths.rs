//! A length and an instant as the wire writes them, for the parameters a
//! factory is handed at `load` (PROTOCOL.md §6.2): a length is a number of
//! seconds, an instant its text. Each is a serde `with` module, so that a
//! typed factory decodes its parameters to the library's own kinds:
//!
//! ```
//! use std::time::{Duration, SystemTime};
//!
//! #[derive(serde::Deserialize)]
//! struct Bakery {
//!     #[serde(with = "petritype_runner::protocol::seconds")]
//!     proof: Duration,
//!     #[serde(with = "petritype_runner::protocol::instant")]
//!     opening: SystemTime,
//! }
//!
//! let bakery: Bakery = serde_json::from_value(serde_json::json!(
//!     {"proof": 300.0, "opening": "2027-01-15T06:00:00.000Z"}
//! ))?;
//! assert_eq!(bakery.proof, Duration::from_secs(300));
//! # Ok::<(), serde_json::Error>(())
//! ```

/// A [`Duration`](std::time::Duration) as a number of seconds, 0 or more.
pub mod seconds {
    use std::time::Duration;

    use serde::{Deserialize, Deserializer, Serializer};

    /// Writes `length` as a number of seconds.
    ///
    /// # Errors
    ///
    /// None of its own: what the serializer says.
    pub fn serialize<S: Serializer>(length: &Duration, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_f64(length.as_secs_f64())
    }

    /// Reads a number of seconds, 0 or more, as a length.
    ///
    /// # Errors
    ///
    /// Anything that is not a number of seconds, 0 or more.
    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Duration, D::Error> {
        let seconds = f64::deserialize(deserializer)?;
        Duration::try_from_secs_f64(seconds).map_err(|_| {
            serde::de::Error::custom(format!(
                "a length is a number of seconds, 0 or more, not {seconds}"
            ))
        })
    }
}

/// A [`SystemTime`](petritype::SystemTime) as the wire writes an instant,
/// `YYYY-MM-DDTHH:MM:SS.mmmZ`, read with or without its fraction.
pub mod instant {
    use petritype::SystemTime;
    use serde::{Deserialize, Deserializer, Serializer};

    use crate::time::{iso8601, parse_iso8601};

    /// Writes `instant` as its text, to the millisecond.
    ///
    /// # Errors
    ///
    /// None of its own: what the serializer says.
    pub fn serialize<S: Serializer>(
        instant: &SystemTime,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&iso8601(*instant))
    }

    /// Reads an instant's text.
    ///
    /// # Errors
    ///
    /// Anything that is not an instant written as the wire writes one, on
    /// or after 1970-01-01T00:00:00Z.
    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<SystemTime, D::Error> {
        let text = String::deserialize(deserializer)?;
        parse_iso8601(&text).ok_or_else(|| {
            serde::de::Error::custom(format!(
                "an instant is written YYYY-MM-DDTHH:MM:SS.mmmZ, not {text:?}"
            ))
        })
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use petritype::SystemTime;
    use serde_json::json;

    #[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
    struct Params {
        #[serde(with = "super::seconds")]
        wait: Duration,
        #[serde(with = "super::instant")]
        from: SystemTime,
    }

    /// A length reads from a number of seconds and an instant from its
    /// text, and each writes back so; anything else is refused.
    #[test]
    fn a_length_is_seconds_and_an_instant_its_text() {
        let read: Params =
            serde_json::from_value(json!({"wait": 2.5, "from": "2027-01-15T09:00:00Z"})).unwrap();
        let nine = SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_003_600);
        assert_eq!(
            read,
            Params {
                wait: Duration::from_millis(2_500),
                from: nine,
            }
        );
        assert_eq!(
            serde_json::to_value(&read).unwrap(),
            json!({"wait": 2.5, "from": "2027-01-15T09:00:00.000Z"})
        );
        for refused in [
            json!({"wait": -1, "from": "2027-01-15T09:00:00Z"}),
            json!({"wait": "2", "from": "2027-01-15T09:00:00Z"}),
            json!({"wait": 2, "from": "2027-01-15"}),
            json!({"wait": 2, "from": 1_800_003_600}),
        ] {
            assert!(
                serde_json::from_value::<Params>(refused.clone()).is_err(),
                "{refused}"
            );
        }
    }
}
