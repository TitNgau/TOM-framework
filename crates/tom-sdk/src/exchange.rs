//! TOM exchange JSON v1. Unknown compatible fields are retained as data.
use crate::{Error, Result};
use serde::de::{self, Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Value, json};
use std::{collections::BTreeSet, fmt};
use tom_core::{OpenProperty, PropertyRef, Span, Time};
use tom_media::{Format, Identity};

pub const DOCUMENT_LIMIT: usize = 1_048_576;
pub const REPRESENTATION: &str = "tom.exchange.record.v1";
pub const EXTENSIONS: &str = "tom.exchange.extensions.v1";
pub const EXTENSION_KEY: &str = "tom-exchange-extensions";

struct Safe(Value);
struct ValueVisitor;
impl<'de> Deserialize<'de> for Safe {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        d.deserialize_any(ValueVisitor)
    }
}
impl<'de> Visitor<'de> for ValueVisitor {
    type Value = Safe;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("bounded JSON containing no bare numbers or duplicate keys")
    }
    fn visit_unit<E: de::Error>(self) -> std::result::Result<Safe, E> {
        Ok(Safe(Value::Null))
    }
    fn visit_bool<E: de::Error>(self, b: bool) -> std::result::Result<Safe, E> {
        Ok(Safe(Value::Bool(b)))
    }
    fn visit_str<E: de::Error>(self, s: &str) -> std::result::Result<Safe, E> {
        Ok(Safe(Value::String(s.into())))
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> std::result::Result<Safe, A::Error> {
        let mut values = Vec::new();
        while let Some(Safe(v)) = a.next_element()? {
            values.push(v);
        }
        Ok(Safe(Value::Array(values)))
    }
    fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> std::result::Result<Safe, A::Error> {
        let mut m = Map::new();
        while let Some((key, Safe(value))) = a.next_entry::<String, Safe>()? {
            if m.insert(key, value).is_some() {
                return Err(de::Error::custom("duplicate key"));
            }
        }
        if let Some(n) = m.get("$number")
            && (m.len() != 1 || !n.as_str().is_some_and(decimal))
        {
            return Err(de::Error::custom("invalid exact decimal"));
        }
        Ok(Safe(Value::Object(m)))
    }
}
fn digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}
fn unsigned(s: &str) -> bool {
    digits(s) && (s == "0" || !s.starts_with('0'))
}
fn decimal(s: &str) -> bool {
    let s = s.strip_prefix('-').unwrap_or(s);
    s.split_once('.')
        .map_or_else(|| unsigned(s), |(a, b)| unsigned(a) && digits(b))
}
fn depth(v: &Value, level: u8) -> Result<()> {
    if level > 64 {
        return Err(Error::invalid("exchange depth"));
    }
    match v {
        Value::Object(m) => m.values().try_for_each(|v| depth(v, level + 1)),
        Value::Array(a) => a.iter().try_for_each(|v| depth(v, level + 1)),
        _ => Ok(()),
    }
}
pub fn parse_value(v: &str) -> Result<Value> {
    if v.len() > DOCUMENT_LIMIT {
        return Err(Error::invalid("exchange size"));
    }
    let Safe(v) = serde_json::from_str(v)?;
    depth(&v, 0)?;
    Ok(v)
}
fn bad(s: &str) -> Error {
    Error::invalid(s)
}
pub(crate) fn field<'a>(v: &'a Value, k: &str) -> Result<&'a str> {
    v.get(k).and_then(Value::as_str).ok_or_else(|| bad(k))
}
pub(crate) fn token(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 160
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}
pub(crate) fn u64str(v: &Value) -> Result<u64> {
    let s = v.as_str().ok_or_else(|| bad("integer string"))?;
    if !unsigned(s) {
        return Err(bad("canonical integer"));
    }
    s.parse().map_err(|_| bad("integer bounds"))
}
fn signed(v: &Value) -> Result<i64> {
    let s = v.as_str().ok_or_else(|| bad("time integer"))?;
    let n: i64 = s.parse().map_err(|_| bad("time bounds"))?;
    if n.to_string() != s {
        return Err(bad("canonical time integer"));
    }
    Ok(n)
}
fn time(v: &Value) -> Result<Time> {
    let a = v
        .as_array()
        .filter(|a| a.len() == 2)
        .ok_or_else(|| bad("rational time"))?;
    let (n, d) = (signed(&a[0])?, signed(&a[1])?);
    let t = Time::new(n, d)?;
    if t.parts() != (n, d) {
        return Err(bad("normalized rational time"));
    }
    Ok(t)
}
pub fn range(v: &Value) -> Result<Span> {
    let a = v
        .as_array()
        .filter(|a| a.len() == 2)
        .ok_or_else(|| bad("range"))?;
    let s = Span::new(time(&a[0])?, time(&a[1])?)?;
    if s.is_empty() || s.start() < Time::ZERO {
        return Err(bad("empty or negative range"));
    }
    Ok(s)
}
fn time_json(t: Time) -> Value {
    let (n, d) = t.parts();
    json!([n.to_string(), d.to_string()])
}
pub fn range_json(s: Span) -> Value {
    json!([time_json(s.start()), time_json(s.end())])
}

pub fn media_json(i: &Identity) -> Value {
    let f = match &i.format {
        Format::Audio(a) => {
            json!({"Audio":{"rate":a.rate.to_string(),"samples":a.samples.to_string()}})
        }
        Format::Visual(v) => {
            json!({"Visual":{"width":v.width.to_string(),"height":v.height.to_string(),"boundaries":v.boundaries.iter().map(|&t|time_json(t)).collect::<Vec<_>>()}})
        }
    };
    json!({"domain":i.domain,"digest":i.digest,"format":f})
}
pub(crate) fn keys(v: &Value, names: &[&str]) -> bool {
    v.as_object()
        .is_some_and(|m| m.len() == names.len() && names.iter().all(|k| m.contains_key(*k)))
}
fn validate_media(v: &Value) -> Result<Time> {
    let digest = field(v, "digest")?;
    if !keys(v, &["domain", "digest", "format"])
        || digest.len() != 64
        || !digest
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(bad("media identity"));
    }
    let f = &v["format"];
    match field(v, "domain")? {
        "sha256:pcm-s16le-mono"
            if keys(f, &["Audio"]) && keys(&f["Audio"], &["rate", "samples"]) =>
        {
            let rate = u64str(&f["Audio"]["rate"])?;
            let samples = u64str(&f["Audio"]["samples"])?;
            if !(8000..=192000).contains(&rate) || samples == 0 || samples > i64::MAX as u64 {
                return Err(bad("audio interpretation"));
            }
            Ok(Time::new(samples as i64, rate as i64)?)
        }
        "sha256:rgb24-pts-zero"
            if keys(f, &["Visual"]) && keys(&f["Visual"], &["width", "height", "boundaries"]) =>
        {
            let v = &f["Visual"];
            if u64str(&v["width"])? == 0 || u64str(&v["height"])? == 0 {
                return Err(bad("visual size"));
            }
            let a = v["boundaries"]
                .as_array()
                .filter(|a| a.len() >= 2)
                .ok_or_else(|| bad("presentation boundaries"))?;
            if time(&a[0])? != Time::ZERO {
                return Err(bad("presentation origin"));
            }
            let mut previous = Time::ZERO;
            for edge in &a[1..] {
                let t = time(edge)?;
                if t <= previous {
                    return Err(bad("presentation order"));
                }
                previous = t;
            }
            Ok(previous)
        }
        _ => Err(bad("media evidence domain")),
    }
}
pub(crate) fn key(v: &Value) -> Result<PropertyRef> {
    let scope = field(v, "scope")?;
    let id = field(v, "id")?;
    if !token(scope) || !token(id) {
        return Err(bad("public identity"));
    }
    Ok(PropertyRef::new(
        format!("exchange/{scope}/{id}"),
        u64str(&v["version"])?,
    )?)
}
pub fn reference(v: &Value) -> Result<Value> {
    key(v)?;
    Ok(json!({"scope":v["scope"],"id":v["id"],"version":v["version"]}))
}
pub fn document(records: Vec<Value>, extensions: Option<Value>) -> Value {
    let mut value = json!({"format":"tom-description","version":"1","records":records});
    if let Some(extensions) = extensions {
        value["extensions"] = extensions;
    }
    value
}

pub fn read(text: &str) -> Result<Value> {
    let v = parse_value(text)?;
    validate_document(&v, "1")?;
    Ok(v)
}

pub(crate) fn validate_document(v: &Value, version: &str) -> Result<()> {
    let m = v.as_object().ok_or_else(|| bad("envelope"))?;
    if m.keys().any(|k| {
        !matches!(k.as_str(), "format" | "version" | "records" | "extensions")
            && !(version == "2" && k == "legacy")
    }) || field(v, "format")? != "tom-description"
        || field(v, "version")? != version
        || v.get("extensions").is_some_and(|v| !v.is_object())
    {
        return Err(bad("unsupported exchange envelope or version"));
    }
    let a = v["records"].as_array().ok_or_else(|| bad("record array"))?;
    let mut ids = BTreeSet::new();
    for r in a {
        if !ids.insert(key(r)?) || !token(field(r, "type")?) || r.get("payload").is_none() {
            return Err(bad("record identity, type or payload"));
        }
        if let Some(media) = r.get("media") {
            let end = validate_media(media)?;
            if let Some(bounds) = r.get("range")
                && range(bounds)?.end() > end
            {
                return Err(bad("range outside media"));
            }
        } else if r.get("range").is_some() {
            return Err(bad("range without media"));
        }
        if r.get("extensions").is_some_and(|v| !v.is_object()) {
            return Err(bad("record extensions"));
        }
    }
    for r in a {
        if let Some(l) = r.get("links") {
            let a = l.as_array().ok_or_else(|| bad("link array"))?;
            for reference in a {
                if !keys(reference, &["scope", "id", "version"]) || !ids.contains(&key(reference)?)
                {
                    return Err(bad("unresolved link"));
                }
            }
        }
    }
    Ok(())
}

pub(crate) fn property(record: &Value) -> Result<OpenProperty> {
    Ok(OpenProperty {
        key: key(record)?,
        representation: REPRESENTATION.into(),
        value: serde_json::to_string(record)?,
    })
}
