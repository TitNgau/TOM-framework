//! JSON v2 graph profile. Local Object keys never appear in this document.
use crate::{
    Error, Result,
    exchange::{self, field, key, keys, reference, token, u64str},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use tom_core::{
    Edit, Endpoint, ObjectRef, OpenProperty, OwnedProperty, PromptOrigin, PromptRef, PromptVersion,
    PropertyRef, Query, RelationKind, SemanticRelation, TextAnchor, TextMapping,
};

const PROMPT: &str = "tom.graph.prompt";
const PROPERTY: &str = "tom.graph.property";
const OBJECT: &str = "tom.graph.object";
const RELATION: &str = "tom.graph.relation";
pub(crate) const OPAQUE: &str = "tom.exchange.v2.opaque";
pub(crate) const EXTENSIONS: &str = "tom.exchange.v2.extensions";
const EXTRAS: &str = "exchange-v2/extensions";

type Rows<'a> = BTreeMap<PropertyRef, &'a Value>;
type Bound = BTreeMap<PropertyRef, ObjectRef>;

pub(crate) fn read(text: &str) -> Result<Value> {
    let doc = exchange::parse_value(text)?;
    exchange::validate_document(&doc, "2")?;
    if let Some(legacy) = doc.get("legacy") {
        exchange::validate_document(legacy, "1")?;
    }
    Ok(doc)
}

fn native(r: &Value) -> Result<(String, u64)> {
    let reference = key(r)?;
    Ok((
        format!("{}/{}", field(r, "scope")?, field(r, "id")?),
        reference.version(),
    ))
}

fn wire(id: &str, v: u64) -> Result<Value> {
    let (scope, id) = id
        .split_once('/')
        .ok_or_else(|| Error::invalid("expected scoped graph identity"))?;
    if !token(scope) || !token(id) || v == 0 {
        return Err(Error::invalid("graph identity"));
    }
    Ok(json!({"scope":scope,"id":id,"version":v.to_string()}))
}

fn row(id: &Value, kind: &str, payload: Value) -> Value {
    let mut record = id.clone();
    record["type"] = json!(kind);
    record["payload"] = payload;
    record
}

fn signature(r: &Value, extra: &[&str]) -> Result<()> {
    let mut fields = vec!["scope", "id", "version", "type", "payload"];
    fields.extend(extra);
    if !keys(r, &fields) {
        return Err(Error::invalid("unsupported fields in known graph record"));
    }
    Ok(())
}

pub(crate) fn media_ref(media: &Value) -> Result<Value> {
    Ok(
        json!({"scope":"tom.media","id":format!("{:x}", Sha256::digest(serde_json::to_vec(media)?)),"version":"1"}),
    )
}

fn origin_to_wire(origin: &PromptOrigin) -> Value {
    match origin {
        PromptOrigin::Human { author } => json!({"human":author}),
        PromptOrigin::External {
            capability,
            receipt,
        } => json!({"capability":capability,"receipt":receipt}),
        PromptOrigin::Legacy { property } => {
            json!({"legacy_id":property.id(),"version":property.version().to_string()})
        }
    }
}

fn origin_from_wire(v: &Value) -> Result<PromptOrigin> {
    if keys(v, &["human"]) {
        Ok(PromptOrigin::Human {
            author: field(v, "human")?.into(),
        })
    } else if keys(v, &["capability", "receipt"]) {
        Ok(PromptOrigin::External {
            capability: field(v, "capability")?.into(),
            receipt: field(v, "receipt")?.into(),
        })
    } else if keys(v, &["legacy_id", "version"]) {
        Ok(PromptOrigin::Legacy {
            property: PropertyRef::new(field(v, "legacy_id")?, u64str(&v["version"])?)?,
        })
    } else {
        Err(Error::invalid("unsupported origin"))
    }
}

fn resolve(rows: &Rows<'_>, bound: &Bound, value: &Value) -> Result<Endpoint> {
    let k = key(value)?;
    let record = rows
        .get(&k)
        .ok_or_else(|| Error::invalid("missing graph endpoint"))?;
    let (id, version) = native(record)?;
    match field(record, "type")? {
        PROMPT => Ok(Endpoint::Prompt(PromptRef::new(id, version)?)),
        PROPERTY => Ok(Endpoint::Property(PropertyRef::new(id, version)?)),
        OBJECT => Ok(Endpoint::Object(
            bound
                .get(&k)
                .ok_or_else(|| Error::invalid("unbound media endpoint"))?
                .clone(),
        )),
        _ => Err(Error::invalid("unsupported graph endpoint")),
    }
}

fn check_links(record: &Value, expected: &[Value]) -> Result<()> {
    if record.get("links") != Some(&json!(expected)) {
        return Err(Error::invalid(
            "graph link declarations do not match endpoints",
        ));
    }
    Ok(())
}

fn parse_relation(
    rows: &Rows<'_>,
    bound: &Bound,
    record: &Value,
) -> Result<(String, SemanticRelation)> {
    signature(record, &["links"])?;
    let (id, v) = native(record)?;
    let p = &record["payload"];
    let expected = ["from", "to", "kind", "evidence"];
    let mut fields = expected.to_vec();
    if p["kind"] == "Mapping" {
        fields.push("mapping");
    }
    if v != 1 || !keys(p, &fields) {
        return Err(Error::invalid("relation representation"));
    }
    check_links(record, &[reference(&p["from"])?, reference(&p["to"])?])?;
    let from = resolve(rows, bound, &p["from"])?;
    let to = resolve(rows, bound, &p["to"])?;
    let kind = if let (Value::String(kind), Endpoint::Prompt(prompt)) = (&p["kind"], &from)
        && kind == "Mapping"
    {
        let m = &p["mapping"];
        if !keys(m, &["unit", "start", "end", "span", "precision"]) {
            return Err(Error::invalid("mapping representation"));
        }
        let index = |k| u32::try_from(u64str(&m[k])?).map_err(|_| Error::invalid("text index"));
        RelationKind::Mapping(TextMapping {
            anchor: TextAnchor {
                prompt: prompt.clone(),
                unit: serde_json::from_value(m["unit"].clone())?,
                start: index("start")?,
                end: index("end")?,
            },
            span: exchange::range(&m["span"])?,
            precision: serde_json::from_value(m["precision"].clone())?,
        })
    } else {
        if !p["kind"].is_string() {
            return Err(Error::invalid("relation kind must be a string"));
        }
        serde_json::from_value(p["kind"].clone())?
    };
    Ok((
        id,
        SemanticRelation {
            from,
            to,
            kind,
            evidence: field(p, "evidence")?.into(),
        },
    ))
}

pub(crate) fn plan(
    doc: &Value,
    q: &Query<'_>,
    bind: impl Fn(&Value, &Value) -> Result<ObjectRef>,
) -> Result<Vec<Edit>> {
    let records = doc["records"]
        .as_array()
        .ok_or_else(|| Error::invalid("record array"))?;
    let rows: Rows<'_> = records
        .iter()
        .map(|r| Ok((key(r)?, r)))
        .collect::<Result<_>>()?;
    let mut bound = Bound::new();
    let mut prompts = Vec::new();
    let mut properties = Vec::new();
    let mut relations = Vec::new();
    let mut opaque = Vec::new();
    for (public, r) in &rows {
        let (id, version) = native(r)?;
        let p = &r["payload"];
        match field(r, "type")? {
            OBJECT => {
                signature(r, &["media"])?;
                if reference(r)? != media_ref(&r["media"])? || !p.is_null() {
                    return Err(Error::invalid("media reference does not match evidence"));
                }
                bound.insert(public.clone(), bind(&reference(r)?, &r["media"])?);
                opaque.push(OpenProperty {
                    key: PropertyRef::new(format!("exchange-v2/{id}"), version)?,
                    representation: OPAQUE.into(),
                    value: serde_json::to_string(r)?,
                });
            }
            PROMPT => {
                signature(r, &[])?;
                if !keys(p, &["text", "origin"]) {
                    return Err(Error::invalid("prompt payload"));
                }
                let new = PromptVersion {
                    key: PromptRef::new(id, version)?,
                    text: field(p, "text")?.into(),
                    origin: origin_from_wire(&p["origin"])?,
                };
                match q.prompt(&new.key) {
                    Some(old) if old != &new => return Err(Error::Conflict),
                    Some(_) => {}
                    None => prompts.push(Edit::RegisterPrompt(new)),
                }
            }
            PROPERTY => properties.push(*r),
            RELATION => relations.push(*r),
            kind if kind.starts_with("tom.graph.") => {
                return Err(Error::invalid("unknown required graph role"));
            }
            _ => opaque.push(OpenProperty {
                key: PropertyRef::new(format!("exchange-v2/{id}"), version)?,
                representation: OPAQUE.into(),
                value: serde_json::to_string(r)?,
            }),
        }
    }
    if let Some(ext) = doc.get("extensions") {
        opaque.push(OpenProperty {
            key: PropertyRef::new(EXTRAS, 1)?,
            representation: EXTENSIONS.into(),
            value: serde_json::to_string(ext)?,
        });
    }
    let mut edits = prompts;
    for r in properties {
        signature(r, &["links"])?;
        let (id, version) = native(r)?;
        let p = &r["payload"];
        if !keys(p, &["owner", "representation", "value"]) {
            return Err(Error::invalid("owned property payload"));
        }
        let representation = field(p, "representation")?;
        if !token(representation) {
            return Err(Error::invalid("owned property type"));
        }
        check_links(r, &[reference(&p["owner"])?])?;
        let new = OwnedProperty {
            owner: resolve(&rows, &bound, &p["owner"])?,
            property: OpenProperty {
                key: PropertyRef::new(id, version)?,
                representation: representation.into(),
                value: serde_json::to_string(&p["value"])?,
            },
        };
        match q
            .owned_properties()
            .find(|old| old.property.key == new.property.key)
        {
            Some(old) if old != &new => return Err(Error::Conflict),
            Some(_) => {}
            None => edits.push(Edit::RegisterOwnedProperty(new)),
        }
    }
    for r in relations {
        let (id, new) = parse_relation(&rows, &bound, r)?;
        match q.semantic_relations().find(|(known, _)| *known == id) {
            Some((_, old)) if old != &new => return Err(Error::Conflict),
            Some(_) => {}
            None => edits.push(Edit::AddRelation { id, relation: new }),
        }
    }
    for p in opaque {
        match q.open_properties().find(|old| old.key == p.key) {
            Some(old) if old != &p => return Err(Error::Conflict),
            Some(_) => {}
            None => edits.push(Edit::RegisterOpenProperty(p)),
        }
    }
    Ok(edits)
}

pub(crate) fn is_graph_property(p: &OpenProperty) -> bool {
    matches!(p.representation.as_str(), OPAQUE | EXTENSIONS)
}

pub(crate) fn write(
    q: &Query<'_>,
    legacy: Value,
    media: impl Fn(&ObjectRef) -> Result<Value>,
) -> Result<String> {
    let mut records = Vec::new();
    let mut media_records = BTreeMap::<PropertyRef, Value>::new();
    let mut endpoint = |endpoint: &Endpoint| match endpoint {
        Endpoint::Prompt(key) => wire(key.id(), key.version()),
        Endpoint::Property(key) if q.owned_properties().any(|p| p.property.key == *key) => {
            wire(key.id(), key.version())
        }
        Endpoint::Property(_) => Err(Error::invalid(
            "legacy property endpoint requires an explicit compatible representation",
        )),
        Endpoint::Object(key) => {
            let identity = media(key)?;
            let id = media_ref(&identity)?;
            let mut r = row(&id, OBJECT, Value::Null);
            r["media"] = identity;
            media_records.insert(exchange::key(&id)?, r);
            Ok(id)
        }
    };
    for prompt in q.prompts() {
        records.push(row(
            &wire(prompt.key.id(), prompt.key.version())?,
            PROMPT,
            json!({"text":prompt.text,"origin":origin_to_wire(&prompt.origin)}),
        ));
    }
    for property in q.owned_properties() {
        let p = &property.property;
        let owner = endpoint(&property.owner)?;
        let mut r = row(
            &wire(p.key.id(), p.key.version())?,
            PROPERTY,
            json!({"owner":owner,"representation":p.representation,"value":exchange::parse_value(&p.value)?}),
        );
        r["links"] = json!([owner]);
        records.push(r);
    }
    for (id, relation) in q.semantic_relations() {
        let from = endpoint(&relation.from)?;
        let to = endpoint(&relation.to)?;
        let mut p = json!({"from":from,"to":to,"evidence":relation.evidence});
        if let RelationKind::Mapping(m) = &relation.kind {
            p["kind"] = json!("Mapping");
            p["mapping"] = json!({
                "unit":m.anchor.unit,"start":m.anchor.start.to_string(),"end":m.anchor.end.to_string(),
                "span":exchange::range_json(m.span),"precision":m.precision,
            });
        } else {
            p["kind"] = json!(relation.kind);
        }
        let mut r = row(&wire(id, 1)?, RELATION, p);
        r["links"] = json!([from, to]);
        records.push(r);
    }
    let mut ext = None;
    for p in q.open_properties() {
        match p.representation.as_str() {
            OPAQUE => {
                let record = exchange::parse_value(&p.value)?;
                if record["type"] == OBJECT {
                    media_records.entry(key(&record)?).or_insert(record);
                } else {
                    records.push(record);
                }
            }
            EXTENSIONS => ext = Some(exchange::parse_value(&p.value)?),
            _ => {}
        }
    }
    records.extend(media_records.into_values());
    let mut doc = exchange::document(records, ext);
    doc["version"] = json!("2");
    if legacy["records"].as_array().is_some_and(|r| !r.is_empty())
        || legacy.get("extensions").is_some()
    {
        doc["legacy"] = legacy;
    }
    let text = serde_json::to_string_pretty(&doc)?;
    read(&text)?;
    Ok(text)
}
