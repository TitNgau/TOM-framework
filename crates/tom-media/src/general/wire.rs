//! Exact JSON rationals for new cross-client calculation requests.
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use tom_core::{Span, Time};

fn parts(value: Time) -> [String; 2] {
    let (n, d) = value.parts();
    [n.to_string(), d.to_string()]
}
fn time(value: [String; 2]) -> Result<Time, &'static str> {
    let integer = |s: &str| {
        s.parse::<i64>()
            .ok()
            .filter(|n| n.to_string() == s)
            .ok_or("canonical rational component")
    };
    let n = integer(&value[0])?;
    let d = integer(&value[1])?;
    let time = Time::new(n, d).map_err(|_| "valid rational required")?;
    if time.parts() == (n, d) {
        Ok(time)
    } else {
        Err("reduced rational required")
    }
}
pub(super) mod exact_time {
    use super::*;
    pub fn serialize<S: Serializer>(value: &Time, s: S) -> Result<S::Ok, S::Error> {
        parts(*value).serialize(s)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Time, D::Error> {
        time(<[String; 2]>::deserialize(d)?).map_err(serde::de::Error::custom)
    }
}
pub(super) mod exact_span {
    use super::*;
    pub fn serialize<S: Serializer>(value: &Span, s: S) -> Result<S::Ok, S::Error> {
        [parts(value.start()), parts(value.end())].serialize(s)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Span, D::Error> {
        let [a, b] = <[[String; 2]; 2]>::deserialize(d)?;
        let a = time(a).map_err(serde::de::Error::custom)?;
        let b = time(b).map_err(serde::de::Error::custom)?;
        Span::new(a, b).map_err(serde::de::Error::custom)
    }
}

pub(super) mod optional_time {
    use super::*;
    pub fn serialize<S: Serializer>(value: &Option<Time>, s: S) -> Result<S::Ok, S::Error> {
        value.map(parts).serialize(s)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Time>, D::Error> {
        Option::<[String; 2]>::deserialize(d)?
            .map(time)
            .transpose()
            .map_err(serde::de::Error::custom)
    }
}
