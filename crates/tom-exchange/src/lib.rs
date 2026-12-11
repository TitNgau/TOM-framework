//! Independent, bounded .tom reader and writer. No Project or media runtime.
#![forbid(unsafe_code)]
mod native;
mod wire;
pub use native::*;
pub use wire::*;

use serde::de::{MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    fs::{self, File, OpenOptions},
    io::{self, BufRead, BufReader, BufWriter, Read, Seek, SeekFrom, Write},
    path::PathBuf,
    sync::Mutex,
};
use tom_core::{ContentMap, ContentRange, Evidence, Region};

pub const MAX_DOCUMENT: usize = 128 * 1024 * 1024;
pub const MAX_LINE: usize = 64 * 1024;
pub const MAX_ROWS: usize = 300_000;
pub const MAX_LINKS: usize = 1_000_000;
pub const MAX_TEXT: usize = 8 * 1024 * 1024;
pub const MAX_TEXT_TOTAL: usize = 32 * 1024 * 1024;
pub const MAX_CHUNK: usize = 32 * 1024;
pub const MAX_PAGE: usize = 512 * 1024;

#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    Json(serde_json::Error),
    Core(tom_core::Error),
    Invalid(&'static str),
    Limit(&'static str),
    Cancelled,
}
pub type Result<T> = std::result::Result<T, Error>;
fn bad(message: &'static str) -> Error {
    Error::Invalid(message)
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => e.fmt(f),
            Self::Cancelled => f.write_str(".tom operation cancelled"),
            Self::Json(e) => e.fmt(f),
            Self::Core(e) => e.fmt(f),
            Self::Invalid(s) => write!(f, "invalid .tom: {s}"),
            Self::Limit(s) => write!(f, ".tom budget exceeded: {s}"),
        }
    }
}
impl std::error::Error for Error {}
impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}
impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Self {
        Self::Json(e)
    }
}
impl From<tom_core::Error> for Error {
    fn from(e: tom_core::Error) -> Self {
        Self::Core(e)
    }
}

struct NoNumbers(Value);
impl<'de> Deserialize<'de> for NoNumbers {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        struct Strict;
        impl<'de> Visitor<'de> for Strict {
            type Value = NoNumbers;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("JSON value without numeric tokens or duplicate keys")
            }
            fn visit_unit<E: serde::de::Error>(self) -> std::result::Result<Self::Value, E> {
                Ok(NoNumbers(Value::Null))
            }
            fn visit_bool<E: serde::de::Error>(
                self,
                v: bool,
            ) -> std::result::Result<Self::Value, E> {
                Ok(NoNumbers(Value::Bool(v)))
            }
            fn visit_str<E: serde::de::Error>(
                self,
                v: &str,
            ) -> std::result::Result<Self::Value, E> {
                Ok(NoNumbers(Value::String(v.to_owned())))
            }
            fn visit_string<E: serde::de::Error>(
                self,
                v: String,
            ) -> std::result::Result<Self::Value, E> {
                Ok(NoNumbers(Value::String(v)))
            }
            fn visit_seq<A: SeqAccess<'de>>(
                self,
                mut a: A,
            ) -> std::result::Result<Self::Value, A::Error> {
                let mut v = Vec::new();
                while let Some(NoNumbers(item)) = a.next_element()? {
                    v.push(item);
                }
                Ok(NoNumbers(Value::Array(v)))
            }
            fn visit_map<A: MapAccess<'de>>(
                self,
                mut a: A,
            ) -> std::result::Result<Self::Value, A::Error> {
                let mut m = Map::new();
                while let Some((key, NoNumbers(v))) = a.next_entry::<String, NoNumbers>()? {
                    if m.insert(key, v).is_some() {
                        return Err(serde::de::Error::custom("duplicate JSON key"));
                    }
                }
                Ok(NoNumbers(Value::Object(m)))
            }
        }
        d.deserialize_any(Strict)
    }
}
fn depth(v: &Value, l: usize) -> Result<()> {
    if l > 32 {
        return Err(Error::Limit("JSON depth"));
    }
    match v {
        Value::Array(a) => {
            for i in a {
                depth(i, l + 1)?;
            }
        }
        Value::Object(m) => {
            if m.len() == 1
                && let Some(value) = m.get("decimal")
            {
                let literal = value.as_str().ok_or_else(|| bad("invalid exact decimal"))?;
                let unsigned = literal.strip_prefix('-').unwrap_or(literal);
                let (whole, fraction) = unsigned
                    .split_once('.')
                    .ok_or_else(|| bad("invalid exact decimal"))?;
                if whole.is_empty()
                    || whole.len() > 1 && whole.starts_with('0')
                    || fraction.is_empty()
                    || fraction.ends_with('0')
                    || !whole
                        .bytes()
                        .chain(fraction.bytes())
                        .all(|c| c.is_ascii_digit())
                {
                    return Err(bad("invalid exact decimal"));
                }
            }
            for i in m.values() {
                depth(i, l + 1)?;
            }
        }
        _ => {}
    }
    Ok(())
}
fn parse(line: &[u8]) -> Result<Value> {
    if line.first() != Some(&b'{') || line.last() != Some(&b'\n') {
        return Err(bad("one JSON object per LF line"));
    }
    let NoNumbers(v) = serde_json::from_slice(line)?;
    depth(&v, 1)?;
    Ok(v)
}
fn bounded_line<R: BufRead>(r: &mut R, line: &mut Vec<u8>) -> Result<()> {
    line.clear();
    loop {
        let available = r.fill_buf()?;
        if available.is_empty() {
            return Err(bad("unexpected EOF before LF"));
        }
        let lf = available.iter().position(|b| *b == b'\n');
        let take = lf.map(|i| i + 1).unwrap_or(available.len());
        if take > MAX_LINE - line.len() {
            return Err(Error::Limit("line bytes"));
        }
        line.extend_from_slice(&available[..take]);
        r.consume(take);
        if lf.is_some() {
            return Ok(());
        }
    }
}
/// Read a line from a header-and-body stream when constructing a document.
pub fn read_json_line(input: &mut impl BufRead) -> Result<Option<Value>> {
    if input.fill_buf()?.is_empty() {
        return Ok(None);
    }
    let mut line = Vec::new();
    bounded_line(input, &mut line)?;
    Ok(Some(parse(&line)?))
}

struct Private {
    file: File,
    path: PathBuf,
}
impl Private {
    fn create() -> Result<Self> {
        let mut bytes = [0u8; 16];
        getrandom::fill(&mut bytes).map_err(|_| bad("temporary identity unavailable"))?;
        let path =
            std::env::temp_dir().join(format!("tom-text-{:032x}", u128::from_be_bytes(bytes)));
        let mut options = OpenOptions::new();
        options.read(true).write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        Ok(Self {
            file: options.open(&path)?,
            path,
        })
    }
}
impl Drop for Private {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

#[derive(Clone, Copy)]
struct Entry {
    offset: u64,
    len: u32,
}
struct TextScan {
    id: String,
    remaining: u64,
    index: u64,
    bytes: u64,
    scalars: u64,
    expected: String,
    hash: Sha256,
}
#[derive(Clone)]
enum Decl {
    Text { scalars: u32 },
    Media(Box<MediaIdentity>),
    Mapping,
    Property,
    Relation,
    Evidence { segment: bool },
    Extension,
}
#[derive(Clone)]
struct Hit {
    ordinal: u32,
    range: ContentRange,
}
pub struct Document {
    pub header: Header,
    pub digest: String,
    backing: Mutex<Private>,
    entries: Vec<Entry>,
    ids: BTreeMap<String, (u32, Decl)>,
    mapping_index: BTreeMap<String, Vec<Hit>>,
    size: usize,
}
#[derive(Debug, Serialize)]
pub struct Page {
    pub rows: Vec<Row>,
    pub next: Option<u32>,
}

impl Document {
    pub fn open(input: impl Read) -> Result<Self> {
        Self::open_checked(input, || Ok(()))
    }

    pub fn open_checked(input: impl Read, mut check: impl FnMut() -> Result<()>) -> Result<Self> {
        check()?;
        let mut reader = BufReader::new(input);
        let mut backing = Private::create()?;
        let mut line = Vec::new();
        let mut spool = BufWriter::new(&mut backing.file);
        let mut hash = Sha256::new();
        let mut size = 0;
        bounded_line(&mut reader, &mut line)?;
        let header: Header = serde_json::from_value(parse(&line)?)?;
        header.validate()?;
        spool.write_all(&line)?;
        hash.update(&line);
        size += line.len();
        let mut entries = Vec::new();
        let mut ids = BTreeMap::new();
        let mut object_refs = BTreeSet::new();
        let mut links = 0;
        let mut total_text = 0u64;
        let mut text: Option<TextScan> = None;
        let digest;
        loop {
            check()?;
            bounded_line(&mut reader, &mut line)?;
            if line.len() > MAX_DOCUMENT - size {
                return Err(Error::Limit("document bytes"));
            }
            let node = parse(&line)?;
            if node.get("kind").and_then(Value::as_str) == Some("footer") {
                check_text(text.take())?;
                let footer: Footer = serde_json::from_value(node)?;
                digest = format!("{:x}", hash.finalize());
                if number(&footer.rows)? != entries.len() as u64
                    || footer.sha256 != digest
                    || !reader.fill_buf()?.is_empty()
                {
                    return Err(bad("footer count, digest or trailing bytes"));
                }
                spool.write_all(&line)?;
                size += line.len();
                break;
            }
            if entries.len() == MAX_ROWS {
                return Err(Error::Limit("body records"));
            }
            let row: Row = serde_json::from_value(node)?;
            if let Row::Text { reference, .. } | Row::Media { reference, .. } = &row
                && !object_refs.insert(*reference)
            {
                return Err(bad("duplicate public ObjectRef in one document"));
            }
            if !matches!(row, Row::TextChunk { .. }) {
                check_text(text.take())?;
            }
            links += row.links().len();
            if links > MAX_LINKS {
                return Err(Error::Limit("references"));
            }
            let declaration = match &row {
                Row::Text {
                    id,
                    encoding,
                    scalars,
                    bytes,
                    sha256,
                    chunks,
                    origin,
                    ..
                } => {
                    if encoding != "utf-8"
                        || matches!(origin, Some(tom_core::TextOrigin::Property { .. }))
                    {
                        return Err(bad("Text encoding or origin"));
                    }
                    use tom_core::TextOrigin;
                    let valid = |source: &str| !source.trim().is_empty() && source.len() <= 4096;
                    let valid_origin = match origin {
                        Some(TextOrigin::Human { author }) => valid(author),
                        Some(TextOrigin::External {
                            capability,
                            receipt,
                        }) => valid(capability) && valid(receipt),
                        _ => true,
                    };
                    if !valid_origin {
                        return Err(bad("invalid Text origin"));
                    }
                    sha(sha256)?;
                    let (bytes, scalars, remaining) =
                        (number(bytes)?, number32(scalars)?, number(chunks)?);
                    if bytes > MAX_TEXT as u64
                        || bytes > MAX_TEXT_TOTAL as u64 - total_text
                        || remaining > MAX_ROWS as u64
                    {
                        return Err(Error::Limit("text extent"));
                    }
                    total_text += bytes;
                    text = Some(TextScan {
                        id: id.clone(),
                        remaining,
                        index: 0,
                        bytes,
                        scalars: scalars.into(),
                        expected: sha256.clone(),
                        hash: Sha256::new(),
                    });
                    Some(Decl::Text { scalars })
                }
                Row::TextChunk {
                    text: id,
                    index,
                    value,
                } => {
                    let scan = text.as_mut().ok_or_else(|| bad("orphan Text chunk"))?;
                    if id != &scan.id
                        || number(index)? != scan.index
                        || scan.remaining == 0
                        || value.is_empty()
                        || value.len() > MAX_CHUNK
                        || value.len() as u64 > scan.bytes
                    {
                        return Err(bad("invalid Text chunk"));
                    }
                    let n = value.chars().count() as u64;
                    if n > scan.scalars {
                        return Err(bad("too many Text scalars"));
                    }
                    scan.bytes -= value.len() as u64;
                    scan.scalars -= n;
                    scan.remaining -= 1;
                    scan.index += 1;
                    scan.hash.update(value.as_bytes());
                    None
                }
                Row::Media {
                    shape, identity, ..
                } => {
                    identity.validate()?;
                    if shape != identity.format.shape() {
                        return Err(bad("media shape differs from layout"));
                    }
                    if matches!(identity.format, MediaFormat::Native { .. }) && header.minor != "1"
                    {
                        return Err(bad("native media requires .tom 1.1"));
                    }
                    Some(Decl::Media(Box::new(identity.clone())))
                }
                Row::Mapping { .. } => Some(Decl::Mapping),
                Row::Relation {
                    category,
                    endpoints,
                    ..
                } => {
                    if !matches!(category.as_str(), "association" | "provenance")
                        || endpoints.is_empty()
                        || endpoints.len() > 64
                    {
                        return Err(bad("required relation category or roles"));
                    }
                    for e in endpoints {
                        identifier(&e.role)?;
                    }
                    Some(Decl::Relation)
                }
                Row::Property { schema, .. } => {
                    identifier(schema)?;
                    Some(Decl::Property)
                }
                Row::Evidence {
                    method,
                    actor,
                    detail,
                    ..
                } => {
                    if method.trim().is_empty()
                        || actor.trim().is_empty()
                        || detail.as_ref().is_some_and(|s| s.trim().is_empty())
                        || method.len()
                            + actor.len()
                            + detail
                                .as_deref()
                                .map_or("declared evidence".len(), str::len)
                            > 4096
                    {
                        return Err(bad("invalid evidence"));
                    }
                    Some(Decl::Evidence {
                        segment: method == "asr-segment",
                    })
                }
                Row::Extension { schema, links, .. } => {
                    identifier(schema)?;
                    if links.len() > 64 {
                        return Err(Error::Limit("extension links"));
                    }
                    Some(Decl::Extension)
                }
            };
            if let (Some(id), Some(decl)) = (row.id(), declaration) {
                identifier(id)?;
                if ids
                    .insert(id.to_owned(), (entries.len() as u32, decl))
                    .is_some()
                {
                    return Err(bad("duplicate record ID"));
                }
            }
            entries.push(Entry {
                offset: size as u64,
                len: line.len() as u32,
            });
            spool.write_all(&line)?;
            hash.update(&line);
            size += line.len();
        }
        spool.flush()?;
        drop(spool);
        let mut doc = Self {
            header,
            digest,
            backing: Mutex::new(backing),
            entries,
            ids,
            mapping_index: BTreeMap::new(),
            size,
        };
        doc.validate_closure(&mut check)?;
        Ok(doc)
    }

    fn validate_closure(&mut self, check: &mut impl FnMut() -> Result<()>) -> Result<()> {
        let index = std::mem::take(&mut self.mapping_index);
        let mut mapping = index;
        let locked = self.backing.get_mut().map_err(|_| bad("reader failed"))?;
        let first = self.entries.first().map_or(0, |e| e.offset);
        locked.file.seek(SeekFrom::Start(first))?;
        let mut read = BufReader::new(&mut locked.file);
        let mut line = Vec::new();
        for (i, _) in self.entries.iter().enumerate() {
            check()?;
            bounded_line(&mut read, &mut line)?;
            // The immutable spool already passed the strict JSON syntax validator.
            let row: Row = serde_json::from_slice(&line)?;
            for id in row.links() {
                if !self.ids.contains_key(id) {
                    return Err(bad("dangling local reference"));
                }
            }
            let known = |id: &str| self.ids.get(id).map(|(_, d)| d);
            let evidence = |id: &str| matches!(known(id), Some(Decl::Evidence { .. }));
            match row {
                Row::Mapping {
                    source,
                    target,
                    precision: p,
                    law: l,
                    boundaries,
                    evidence: e,
                    ..
                } => {
                    if !evidence(&e) {
                        return Err(bad("mapping evidence is not an evidence row"));
                    }
                    if matches!(known(&e), Some(Decl::Evidence { segment: true }))
                        && (p != "segment" || l.as_deref().is_some_and(|law| law != "whole"))
                    {
                        return Err(bad("ASR segment does not certify finer boundaries"));
                    }
                    let a = source.content()?;
                    let b = target.content()?;
                    for (scope, range) in [(&source, &a), (&target, &b)] {
                        match known(&scope.object) {
                            Some(Decl::Text { scalars }) if matches!(range,ContentRange::TextScalars{end,..} if end<=scalars) =>
                                {}
                            Some(Decl::Media(identity)) => identity.contains(range)?,
                            _ => return Err(bad("mapping endpoint kind or bounds")),
                        }
                        mapping.entry(scope.object.clone()).or_default().push(Hit {
                            ordinal: i as u32,
                            range: range.clone(),
                        });
                    }
                    let placeholder =
                        "00000000000000000000000000000001:00000000000000000000000000000001@1"
                            .parse()?;
                    let claim = ContentMap {
                        source: Region {
                            object: placeholder,
                            range: a,
                        },
                        target: Region {
                            object: placeholder,
                            range: b,
                        },
                        precision: precision(&p)?,
                        law: law(l.as_deref(), &boundaries)?,
                        evidence: Evidence {
                            actor: "validation".into(),
                            method: "validation".into(),
                            detail: "validation".into(),
                        },
                    };
                    claim.validate_structure()?;
                }
                Row::Property {
                    owner, evidence: e, ..
                } => {
                    if !evidence(&e)
                        || !matches!(
                            known(&owner),
                            Some(Decl::Text { .. } | Decl::Media(_) | Decl::Mapping)
                        )
                    {
                        return Err(bad("property owner or evidence"));
                    }
                }
                Row::Relation {
                    category,
                    endpoints,
                    evidence: e,
                    ..
                } => {
                    if !evidence(&e)
                        || endpoints.iter().any(|ep| {
                            !matches!(known(&ep.object), Some(Decl::Media(_) | Decl::Text { .. }))
                        })
                    {
                        return Err(bad("relation endpoint or evidence"));
                    }
                    if category == "provenance"
                        && (!endpoints.iter().any(|ep| ep.role.starts_with("in."))
                            || !endpoints.iter().any(|ep| ep.role.starts_with("out."))
                            || endpoints.iter().any(|ep| {
                                !(ep.role.starts_with("in.") || ep.role.starts_with("out."))
                            }))
                    {
                        return Err(bad("provenance requires input and output roles"));
                    }
                }
                _ => {}
            }
        }
        self.mapping_index = mapping;
        Ok(())
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
    pub fn byte_len(&self) -> usize {
        self.size
    }
    pub fn row(&self, index: u32) -> Result<Row> {
        let entry = self
            .entries
            .get(index as usize)
            .ok_or_else(|| bad("row index"))?;
        let mut bytes = vec![0; entry.len as usize];
        let mut file = self.backing.lock().map_err(|_| bad("reader failed"))?;
        file.file.seek(SeekFrom::Start(entry.offset))?;
        file.file.read_exact(&mut bytes)?;
        Ok(serde_json::from_slice(&bytes)?)
    }
    pub fn record(&self, id: &str) -> Result<Row> {
        self.row(self.ordinal(id)?)
    }
    pub fn ordinal(&self, id: &str) -> Result<u32> {
        self.ids
            .get(id)
            .map(|(index, _)| *index)
            .ok_or_else(|| bad("missing record"))
    }
    pub fn rows(&self) -> impl Iterator<Item = Result<Row>> + '_ {
        (0..self.len() as u32).map(|i| self.row(i))
    }
    pub fn text(&self, id: &str) -> Result<String> {
        let start = self.ordinal(id)?;
        let Row::Text { chunks, bytes, .. } = self.row(start)? else {
            return Err(bad("not Text"));
        };
        let mut out = String::with_capacity(number(&bytes)? as usize);
        for offset in 1..=number32(&chunks)? {
            let Row::TextChunk { value, .. } = self.row(start + offset)? else {
                return Err(bad("missing chunk"));
            };
            out.push_str(&value);
        }
        Ok(out)
    }
    pub fn closure(&self, ids: &[String]) -> Result<BTreeSet<u32>> {
        let mut pending = ids
            .iter()
            .map(|id| self.ordinal(id))
            .collect::<Result<Vec<_>>>()?;
        let mut seen = BTreeSet::new();
        while let Some(index) = pending.pop() {
            if !seen.insert(index) {
                continue;
            }
            let row = self.row(index)?;
            for link in row.links() {
                pending.push(self.ordinal(link)?);
            }
            if let Row::Text { chunks, .. } = row {
                pending.extend(index + 1..=index + number32(&chunks)?);
            }
        }
        Ok(seen)
    }
    pub fn page(
        &self,
        from: u32,
        limit: usize,
        owner: Option<&str>,
        range: Option<&ContentRange>,
    ) -> Result<Page> {
        if from as usize > self.entries.len() || !(1..=1024).contains(&limit) {
            return Err(Error::Limit("page cursor or count"));
        }
        if range.is_some() && owner.is_none() {
            return Err(bad("range requires owner"));
        }
        let mut rows = Vec::new();
        let mut bytes = 64;
        let mut counter = None;
        let indices: Box<dyn Iterator<Item = u32> + '_> = if let Some(owner) = owner {
            self.ordinal(owner)?;
            let hits = self
                .mapping_index
                .get(owner)
                .map(Vec::as_slice)
                .unwrap_or_default();
            let start = hits.partition_point(|hit| hit.ordinal < from);
            let mut previous = None;
            Box::new(hits[start..].iter().filter_map(move |m| {
                if range.is_some_and(|r| !r.overlaps(&m.range)) || previous == Some(m.ordinal) {
                    return None;
                }
                previous = Some(m.ordinal);
                Some(m.ordinal)
            }))
        } else {
            Box::new(from..self.len() as u32)
        };
        for index in indices {
            let row = self.row(index)?;
            let row_size = serde_json::to_vec(&row)?.len() + 1;
            if rows.len() == limit || bytes + row_size > MAX_PAGE {
                counter = Some(index);
                break;
            }
            bytes += row_size;
            rows.push(row);
        }
        Ok(Page {
            rows,
            next: counter,
        })
    }

    /// Construct an explicit reference-closed selection, preserving body bytes.
    pub fn select(&self, ids: &[String]) -> Result<Self> {
        if ids.is_empty() {
            return Err(bad("empty selection"));
        }
        let indices = self.closure(ids)?;
        let mut file = Private::create()?;
        {
            let mut output = BufWriter::new(&mut file.file);
            let mut hash = Sha256::new();
            let mut backing = self.backing.lock().map_err(|_| bad("reader failed"))?;
            let header_len = self
                .entries
                .first()
                .ok_or_else(|| bad("empty selection"))?
                .offset as usize;
            let mut bytes = vec![0; header_len];
            backing.file.seek(SeekFrom::Start(0))?;
            backing.file.read_exact(&mut bytes)?;
            output.write_all(&bytes)?;
            hash.update(&bytes);
            for &i in &indices {
                let e = self.entries[i as usize];
                bytes.resize(e.len as usize, 0);
                backing.file.seek(SeekFrom::Start(e.offset))?;
                backing.file.read_exact(&mut bytes)?;
                output.write_all(&bytes)?;
                hash.update(&bytes);
            }
            serde_json::to_writer(
                &mut output,
                &Footer {
                    kind: "footer".into(),
                    rows: indices.len().to_string(),
                    sha256: format!("{:x}", hash.finalize()),
                },
            )?;
            output.write_all(b"\n")?;
            output.flush()?;
        }
        file.file.seek(SeekFrom::Start(0))?;
        Self::open(&mut file.file)
    }

    /// Writes validated bytes verbatim, preserving unknown optional payloads.
    pub fn write_to(&self, mut out: impl Write) -> Result<()> {
        let mut file = self.backing.lock().map_err(|_| bad("reader failed"))?;
        file.file.seek(SeekFrom::Start(0))?;
        io::copy(&mut file.file, &mut out)?;
        Ok(())
    }
}
fn check_text(text: Option<TextScan>) -> Result<()> {
    if let Some(scan) = text
        && (scan.remaining != 0
            || scan.bytes != 0
            || scan.scalars != 0
            || format!("{:x}", scan.hash.finalize()) != scan.expected)
    {
        return Err(bad("Text length, chunks or digest mismatch"));
    }
    Ok(())
}

/// Write a constructed document after validating its complete reference closure.
pub fn write(header: &Header, rows: impl IntoIterator<Item = Row>, out: impl Write) -> Result<()> {
    header.validate()?;
    let mut scratch = Private::create()?;
    let mut file = BufWriter::new(&mut scratch.file);
    let mut hash = Sha256::new();
    let mut line = serde_json::to_vec(header)?;
    line.push(b'\n');
    if line.len() > MAX_LINE {
        return Err(Error::Limit("header bytes"));
    }
    file.write_all(&line)?;
    hash.update(&line);
    let mut total = line.len();
    let mut count = 0;
    for row in rows {
        line = serde_json::to_vec(&row)?;
        line.push(b'\n');
        count += 1;
        if line.len() > MAX_LINE || line.len() > MAX_DOCUMENT - total || count > MAX_ROWS {
            return Err(Error::Limit("writer bounds"));
        }
        total += line.len();
        file.write_all(&line)?;
        hash.update(&line);
    }
    serde_json::to_writer(
        &mut file,
        &Footer {
            kind: "footer".into(),
            rows: count.to_string(),
            sha256: format!("{:x}", hash.finalize()),
        },
    )?;
    file.write_all(b"\n")?;
    file.flush()?;
    drop(file);
    scratch.file.seek(SeekFrom::Start(0))?;
    Document::open(&mut scratch.file)?.write_to(out)
}
