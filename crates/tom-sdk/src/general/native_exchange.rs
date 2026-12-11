//! Export a selected closure of authored Text, media and ContentMap facts.
use super::*;
use tom_core::{ContentMap, ContentRange, Fact, MapLaw, PrecisionKind, Region};
use tom_exchange::{Header, MediaIdentity, PublicRange, Row, hex_sha, time_pair};

impl Session {
    /// Export immutable declarations for selected mappings and independent Text.
    /// Media bytes are supplied and verified separately by the receiving authority.
    pub fn write_text_exchange_selection(
        &self,
        access: Access,
        document: &str,
        mapping_ids: &[String],
        texts: &[ObjectRef],
        out: impl Write,
        cancel: &Cancel,
    ) -> Result<()> {
        access.require(Access::Read)?;
        tom_exchange::identifier(document)?;
        if mapping_ids.len().saturating_add(texts.len()) > 1024
            || (mapping_ids.is_empty() && texts.is_empty())
        {
            return Err(Error::invalid("empty or oversized exchange selection"));
        }
        let query = self.project.query();
        let mut seen = std::collections::BTreeSet::new();
        let mut keys = std::collections::BTreeSet::from_iter(texts.iter().copied());
        if texts.iter().any(|key| query.text_version(key).is_none()) {
            return Err(Error::invalid(
                "explicit Text selection requires an active Text version",
            ));
        }
        let mut mappings = Vec::new();
        for id in mapping_ids {
            cancel.check()?;
            if !seen.insert(id) {
                return Err(Error::invalid("duplicate mapping selection"));
            }
            let Some(Fact::ContentMap(map)) = query.fact(id) else {
                return Err(Error::invalid("selected fact is not an active ContentMap"));
            };
            keys.extend([map.source.object, map.target.object]);
            mappings.push(map);
        }
        let ids = keys
            .into_iter()
            .enumerate()
            .map(|(i, key)| (key, format!("o{i}")))
            .collect::<BTreeMap<_, _>>();
        let mut native = false;
        let mut rows = Vec::new();
        let mut text_bytes = 0;
        for (&key, id) in &ids {
            cancel.check()?;
            match query.object(&key) {
                Some(ObjectVersion::Text(value)) => {
                    let text = value.content()?;
                    text_bytes += text.len();
                    if text_bytes > tom_exchange::MAX_TEXT_TOTAL {
                        return Err(tom_core::Error::ResourceLimit.into());
                    }
                    // Leave room within the line budget even for six-byte JSON escapes.
                    let mut remaining = text;
                    let mut chunks = Vec::new();
                    while !remaining.is_empty() {
                        let mut end = remaining.len().min(8192);
                        while !remaining.is_char_boundary(end) {
                            end -= 1;
                        }
                        let (chunk, tail) = remaining.split_at(end);
                        chunks.push(Row::TextChunk {
                            text: id.clone(),
                            index: chunks.len().to_string(),
                            value: chunk.into(),
                        });
                        remaining = tail;
                    }
                    rows.push(Row::Text {
                        id: id.clone(),
                        reference: key,
                        encoding: "utf-8".into(),
                        scalars: value.scalar_count().to_string(),
                        bytes: text.len().to_string(),
                        sha256: hex_sha(&value.sha256()),
                        chunks: chunks.len().to_string(),
                        origin: Some(value.origin.clone()),
                    });
                    rows.extend(chunks);
                }
                Some(ObjectVersion::Media(value)) => {
                    let identity = MediaIdentity::from_native(value)?;
                    rows.push(Row::Media {
                        id: id.clone(),
                        reference: key,
                        shape: identity.format.shape().into(),
                        identity,
                    });
                    native = true;
                }
                _ => {
                    return Err(Error::invalid(
                        "selection requires Text or source-backed native media",
                    ));
                }
            }
        }
        for (i, map) in mappings.into_iter().enumerate() {
            cancel.check()?;
            let evidence = format!("e{i}");
            rows.push(Row::Evidence {
                id: evidence.clone(),
                method: map.evidence.method.clone(),
                actor: map.evidence.actor.clone(),
                detail: Some(map.evidence.detail.clone()),
            });
            rows.push(mapping_row(map, &ids, format!("m{i}"), evidence));
        }
        let header = if native {
            Header::with_native_media(document.into())
        } else {
            Header::new(document.into())
        };
        tom_exchange::write(&header, rows, out)?;
        Ok(())
    }
}

fn mapping_row(
    map: &ContentMap,
    ids: &BTreeMap<ObjectRef, String>,
    id: String,
    evidence: String,
) -> Row {
    let (law, boundaries) = match &map.law {
        MapLaw::Whole => ("whole", vec![]),
        MapLaw::Affine => ("affine", vec![]),
        MapLaw::Boundaries(values) => (
            "boundaries",
            values
                .iter()
                .map(|[a, b]| [a.to_string(), b.to_string()])
                .collect(),
        ),
    };
    let precision = match map.precision {
        PrecisionKind::Segment => "segment",
        PrecisionKind::Word => "word",
        PrecisionKind::Grapheme => "grapheme",
        PrecisionKind::Orthographic => "orthographic",
        PrecisionKind::Token => "token",
        PrecisionKind::Exact => "exact",
    };
    Row::Mapping {
        id,
        source: public_range(&map.source, ids),
        target: public_range(&map.target, ids),
        precision: precision.into(),
        evidence,
        law: Some(law.into()),
        boundaries,
    }
}

fn public_range(region: &Region, ids: &BTreeMap<ObjectRef, String>) -> PublicRange {
    let mut rect = None;
    let mut span = None;
    let mut ordinal =
        |start: u64, end: u64| span = Some(json!([start.to_string(), end.to_string()]));
    let unit = match region.range {
        ContentRange::AudioSamples { start, end } => {
            ordinal(start, end);
            "sample"
        }
        ContentRange::VisualFrames { start, end } => {
            ordinal(start, end);
            "frame"
        }
        ContentRange::TextScalars { start, end } => {
            ordinal(start.into(), end.into());
            "scalar"
        }
        ContentRange::VisualTime(range) => {
            span = Some(json!([time_pair(range.start()), time_pair(range.end())]));
            "time"
        }
        ContentRange::VisualPixels {
            x,
            y,
            width,
            height,
        } => {
            rect = Some([x, y, width, height].map(|n| n.to_string()));
            "pixel"
        }
    };
    PublicRange {
        object: ids[&region.object].clone(),
        unit: unit.into(),
        span,
        rect,
    }
}
