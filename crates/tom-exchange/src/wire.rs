use crate::{Result, bad};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tom_core::{ContentRange, ObjectRef, Span, TextOrigin, Time};

pub const FORMAT: &str = "tom.text-exchange";

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Header {
    pub kind: String,
    pub format: String,
    pub major: String,
    pub minor: String,
    pub document: String,
    pub requires: Vec<String>,
}
impl Header {
    pub fn new(document: String) -> Self {
        Self {
            kind: "header".into(),
            format: FORMAT.into(),
            major: "1".into(),
            minor: "0".into(),
            document,
            requires: vec![],
        }
    }
    pub fn with_native_media(document: String) -> Self {
        Self {
            minor: "1".into(),
            requires: vec![crate::NATIVE_MEDIA.into()],
            ..Self::new(document)
        }
    }

    pub(crate) fn validate(&self) -> Result<()> {
        if self.kind != "header"
            || self.format != FORMAT
            || self.major != "1"
            || !(self.minor == "0" && self.requires.is_empty()
                || self.minor == "1" && self.requires == [crate::NATIVE_MEDIA])
        {
            return Err(bad("unsupported format or required feature"));
        }
        identifier(&self.document)
    }
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Footer {
    pub kind: String,
    pub rows: String,
    pub sha256: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PublicRange {
    pub object: String,
    pub unit: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub span: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rect: Option<[String; 4]>,
}
impl PublicRange {
    pub fn content(&self) -> Result<ContentRange> {
        identifier(&self.object)?;
        if self.unit == "pixel" {
            if self.span.is_some() {
                return Err(bad("pixel range has span"));
            }
            let [x, y, w, h] = self
                .rect
                .as_ref()
                .ok_or_else(|| bad("missing pixel rectangle"))?;
            let rect = ContentRange::VisualPixels {
                x: number32(x)?,
                y: number32(y)?,
                width: number32(w)?,
                height: number32(h)?,
            };
            if number(w)? == 0 || number(h)? == 0 {
                return Err(bad("empty rectangle"));
            }
            return Ok(rect);
        }
        if self.rect.is_some() {
            return Err(bad("rectangle in non-spatial range"));
        }
        let value = self.span.clone().ok_or_else(|| bad("missing span"))?;
        if self.unit == "time" {
            let [a, b]: [[String; 2]; 2] = serde_json::from_value(value)?;
            let span = Span::new(time(&a)?, time(&b)?)?;
            if span.is_empty() || span.start() < Time::ZERO {
                return Err(bad("empty or negative span"));
            }
            return Ok(ContentRange::VisualTime(span));
        }
        let [a, b]: [String; 2] = serde_json::from_value(value)?;
        let (start, end) = (number(&a)?, number(&b)?);
        if start >= end {
            return Err(bad("empty or reversed span"));
        }
        Ok(match self.unit.as_str() {
            "scalar" => ContentRange::TextScalars {
                start: number32(&a)?,
                end: number32(&b)?,
            },
            "sample" => ContentRange::AudioSamples { start, end },
            "frame" => ContentRange::VisualFrames { start, end },
            _ => return Err(bad("unknown coordinate unit")),
        })
    }
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct MediaIdentity {
    pub container_sha256: String,
    pub decoded_sha256: String,
    pub stream: String,
    pub channel: Option<String>,
    pub format: MediaFormat,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "layout", rename_all = "kebab-case", deny_unknown_fields)]
pub enum MediaFormat {
    Native {
        interpretation: Box<crate::NativeInterpretation>,
    },
    S16leMono {
        rate: String,
        samples: String,
    },
    Rgb24 {
        width: String,
        height: String,
        frames: String,
        grid_sha256: String,
        duration: Option<[String; 2]>,
    },
}

impl MediaFormat {
    pub fn shape(&self) -> &'static str {
        match self {
            Self::S16leMono { .. } => "audio",
            Self::Rgb24 { .. } => "visual",
            Self::Native { interpretation } => interpretation.signal.shape(),
        }
    }
}

impl MediaIdentity {
    pub fn validate(&self) -> Result<()> {
        sha(&self.container_sha256)?;
        sha(&self.decoded_sha256)?;
        number32(&self.stream)?;
        match &self.format {
            MediaFormat::Native { interpretation } => {
                interpretation.validate(self.channel.as_deref())?
            }
            MediaFormat::S16leMono { rate, samples } => {
                number32(
                    self.channel
                        .as_deref()
                        .ok_or_else(|| bad("missing Audio channel"))?,
                )?;
                if number32(rate)? == 0 || number(samples)? == 0 {
                    return Err(bad("nonpositive Audio extent"));
                }
            }
            MediaFormat::Rgb24 {
                width,
                height,
                frames,
                grid_sha256,
                duration,
            } => {
                sha(grid_sha256)?;
                if self.channel.is_some() || number32(width)? == 0 || number32(height)? == 0 {
                    return Err(bad("invalid Visual member"));
                }
                let n = number(frames)?;
                if let Some(d) = duration {
                    if n == 0 || time(d)? <= Time::ZERO {
                        return Err(bad("invalid Visual timing"));
                    }
                } else if n != 0 {
                    return Err(bad("static Visual has no intrinsic frames"));
                }
            }
        }
        Ok(())
    }

    pub(crate) fn contains(&self, coordinate: &ContentRange) -> Result<()> {
        match (&self.format, coordinate) {
            (MediaFormat::Native { interpretation }, coordinate) => {
                interpretation.signal.contains(coordinate)
            }
            (MediaFormat::S16leMono { samples, .. }, ContentRange::AudioSamples { end, .. })
                if *end <= number(samples)? =>
            {
                Ok(())
            }
            (MediaFormat::Rgb24 { frames, .. }, ContentRange::VisualFrames { end, .. })
                if *end <= number(frames)? =>
            {
                Ok(())
            }
            (
                MediaFormat::Rgb24 {
                    duration: Some(duration),
                    ..
                },
                ContentRange::VisualTime(span),
            ) if span.end() <= time(duration)? => Ok(()),
            (
                MediaFormat::Rgb24 { width, height, .. },
                ContentRange::VisualPixels {
                    x,
                    y,
                    width: w,
                    height: h,
                },
            ) if x
                .checked_add(*w)
                .is_some_and(|end| number32(width).is_ok_and(|v| end <= v))
                && y.checked_add(*h)
                    .is_some_and(|end| number32(height).is_ok_and(|v| end <= v)) =>
            {
                Ok(())
            }
            _ => Err(bad("range outside media")),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Endpoint {
    pub object: String,
    pub role: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Row {
    Text {
        id: String,
        #[serde(rename = "ref")]
        reference: ObjectRef,
        encoding: String,
        scalars: String,
        bytes: String,
        sha256: String,
        chunks: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        origin: Option<TextOrigin>,
    },
    TextChunk {
        text: String,
        index: String,
        value: String,
    },
    Media {
        id: String,
        #[serde(rename = "ref")]
        reference: ObjectRef,
        shape: String,
        identity: MediaIdentity,
    },
    Mapping {
        id: String,
        source: PublicRange,
        target: PublicRange,
        precision: String,
        evidence: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        law: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        boundaries: Vec<[String; 2]>,
    },
    Property {
        id: String,
        owner: String,
        #[serde(rename = "type")]
        schema: String,
        value: Value,
        evidence: String,
    },
    Relation {
        id: String,
        #[serde(rename = "type")]
        category: String,
        endpoints: Vec<Endpoint>,
        evidence: String,
    },
    Evidence {
        id: String,
        method: String,
        actor: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    },
    Extension {
        id: String,
        #[serde(rename = "type")]
        schema: String,
        links: Vec<String>,
        payload: Value,
    },
}
impl Row {
    pub fn id(&self) -> Option<&str> {
        match self {
            Self::Text { id, .. }
            | Self::Media { id, .. }
            | Self::Mapping { id, .. }
            | Self::Property { id, .. }
            | Self::Relation { id, .. }
            | Self::Evidence { id, .. }
            | Self::Extension { id, .. } => Some(id),
            Self::TextChunk { .. } => None,
        }
    }
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Text { .. } => "text",
            Self::Media { .. } => "media",
            Self::Mapping { .. } => "mapping",
            Self::Property { .. } => "property",
            Self::Relation { .. } => "relation",
            Self::Evidence { .. } => "evidence",
            Self::Extension { .. } => "extension",
            Self::TextChunk { .. } => "text-chunk",
        }
    }
    pub fn links(&self) -> Vec<&str> {
        match self {
            Self::TextChunk { text, .. } => vec![text],
            Self::Mapping {
                source,
                target,
                evidence,
                ..
            } => vec![&source.object, &target.object, evidence],
            Self::Property {
                owner, evidence, ..
            } => vec![owner, evidence],
            Self::Relation {
                endpoints,
                evidence,
                ..
            } => endpoints
                .iter()
                .map(|e| e.object.as_str())
                .chain([evidence.as_str()])
                .collect(),
            Self::Extension { links, .. } => links.iter().map(String::as_str).collect(),
            _ => Vec::new(),
        }
    }
}

pub fn precision(s: &str) -> Result<tom_core::PrecisionKind> {
    use tom_core::PrecisionKind::*;
    Ok(match s {
        "segment" => Segment,
        "word" => Word,
        "grapheme" => Grapheme,
        "orthographic" => Orthographic,
        "token" => Token,
        "exact" => Exact,
        _ => return Err(bad("unknown precision")),
    })
}

pub fn law(name: Option<&str>, boundaries: &[[String; 2]]) -> Result<tom_core::MapLaw> {
    use tom_core::MapLaw::*;
    Ok(match name.unwrap_or("whole") {
        "whole" if boundaries.is_empty() => Whole,
        "affine" if boundaries.is_empty() => Affine,
        "boundaries" => Boundaries(
            boundaries
                .iter()
                .map(|[a, b]| Ok([number(a)?, number(b)?]))
                .collect::<Result<_>>()?,
        ),
        _ => return Err(bad("invalid mapping law")),
    })
}
pub fn identifier(s: &str) -> Result<()> {
    if s.is_empty()
        || s.len() > 96
        || !s.as_bytes()[0].is_ascii_alphanumeric()
        || !s
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        return Err(bad("invalid local ID"));
    }
    Ok(())
}
pub fn number(s: &str) -> Result<u64> {
    if s.is_empty() || (s.len() > 1 && s.starts_with('0')) || !s.bytes().all(|b| b.is_ascii_digit())
    {
        return Err(bad("noncanonical decimal integer"));
    }
    s.parse().map_err(|_| bad("integer overflow"))
}
pub fn number32(s: &str) -> Result<u32> {
    number(s)?.try_into().map_err(|_| bad("integer overflow"))
}
pub fn time([a, b]: &[String; 2]) -> Result<Time> {
    let n = a.parse::<i64>().map_err(|_| bad("invalid numerator"))?;
    let d = number(b)?
        .try_into()
        .map_err(|_| bad("denominator overflow"))?;
    if a != &n.to_string() || d <= 0 {
        return Err(bad("noncanonical rational"));
    }
    let t = Time::new(n, d)?;
    if t.parts() != (n, d) {
        return Err(bad("unreduced rational"));
    }
    Ok(t)
}
pub fn sha(value: &str) -> Result<()> {
    if value.len() != 64
        || !value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(bad("invalid SHA-256"));
    }
    Ok(())
}
