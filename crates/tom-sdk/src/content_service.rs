//! R3 adapter from offline documents to verified authority transactions.
use super::*;
use serde::Serialize;
use std::{sync::Arc, time::Instant};
use tom_core::{
    AnnotationOwner, ContentMap, ContentRange, Evidence, Fact, Region, Role, TextOrigin,
    TextVersion,
};
use tom_exchange::{Document, MediaFormat, MediaIdentity, Row};

#[derive(Clone, Debug)]
pub struct BindingProof {
    document: String,
    record: String,
    host: tom_core::IssuerId,
    file: String,
    issued: Instant,
    assume_sdr: bool,
}

struct Handle {
    doc: Arc<Document>,
    access: Access,
    last: Instant,
}

struct Upload {
    access: Access,
    path: PathBuf,
    file: File,
    bytes: usize,
    expected: usize,
    last: Instant,
}
impl Drop for Upload {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

#[derive(Default)]
pub(super) struct ExchangeState {
    docs: BTreeMap<String, Handle>,
    proofs: BTreeMap<String, BindingProof>,
    uploads: BTreeMap<String, Upload>,
}

impl Session {
    pub fn verify_text_exchange_binding(
        &self,
        access: Access,
        doc: &Document,
        record: &str,
        file: &str,
        cancel: &Cancel,
    ) -> Result<BindingProof> {
        self.verify_text_exchange_binding_with_sdr(access, doc, record, file, false, cancel)
    }

    pub fn verify_text_exchange_binding_with_sdr(
        &self,
        access: Access,
        doc: &Document,
        record: &str,
        file: &str,
        assume_sdr: bool,
        cancel: &Cancel,
    ) -> Result<BindingProof> {
        access.require(Access::Full)?;
        let Row::Media {
            reference,
            identity,
            ..
        } = doc.record(record)?
        else {
            return Err(Error::invalid("not a media declaration"));
        };
        if matches!(identity.format, MediaFormat::Native { .. }) {
            self.checked_native_media(
                reference,
                &identity,
                file,
                assume_sdr,
                self.native_binding_byte_limit()?,
                cancel,
            )?;
        } else {
            self.checked_tom_media(doc, record, file, cancel)?;
        }
        Ok(BindingProof {
            document: doc.digest.clone(),
            record: record.into(),
            host: self.project.issuer(),
            file: file.into(),
            issued: Instant::now(),
            assume_sdr,
        })
    }

    fn checked_native_media(
        &self,
        reference: ObjectRef,
        identity: &MediaIdentity,
        file: &str,
        assume_sdr: bool,
        limit: u64,
        cancel: &Cancel,
    ) -> Result<super::general_service::NativeBinding> {
        use crate::general::{Budget, DecodeRequest, ImportRequest};
        let MediaFormat::Native { interpretation } = &identity.format else {
            return Err(Error::invalid("native media interpretation required"));
        };
        let prepared = self.prepare_native_binding(
            reference,
            tom_exchange::decode_sha(&interpretation.request_sha256)?,
            ImportRequest {
                file: file.into(),
                provider: interpretation.provider.clone(),
                decode: DecodeRequest {
                    assume_sdr,
                    member: Member {
                        stream: tom_exchange::number32(&identity.stream)?,
                        channel: identity
                            .channel
                            .as_deref()
                            .map(tom_exchange::number32)
                            .transpose()?,
                    },
                },
                budget: Budget {
                    temporary_bytes: limit,
                    working_bytes: Budget::default()
                        .working_bytes
                        .min(self.media_policy().max_task_working_bytes),
                    ..Budget::default()
                },
            },
            cancel,
        )?;
        if &MediaIdentity::from_native(&prepared.object)? != identity {
            return Err(tom_media::Error::Replaced.into());
        }
        Ok(prepared)
    }

    fn checked_tom_media(
        &self,
        doc: &Document,
        record: &str,
        file: &str,
        cancel: &Cancel,
    ) -> Result<(ObjectVersion, MediaBinding)> {
        let Row::Media {
            reference,
            identity,
            ..
        } = doc.record(record)?
        else {
            return Err(Error::invalid("not a media declaration"));
        };
        let member = Member {
            stream: tom_exchange::number32(&identity.stream)?,
            channel: identity
                .channel
                .as_deref()
                .map(tom_exchange::number32)
                .transpose()?,
        };
        let path = read_path(&self.resources, file)?;
        let port = self
            .ffmpeg
            .bind(&path, Some(&identity.container_sha256), cancel)?;
        let decoded = port.identity(member, cancel)?;
        let (object, format) = match decoded.format {
            Format::Audio(a) => (
                ObjectVersion::Audio(AudioVersion {
                    key: reference,
                    resource: Self::resource_name(&port, member),
                    pcm: Pcm {
                        sample_rate: a.rate,
                        frames: a.samples,
                    },
                    sha256: digest(&decoded.digest)?,
                }),
                MediaFormat::S16leMono {
                    rate: a.rate.to_string(),
                    samples: a.samples.to_string(),
                },
            ),
            Format::Visual(v) => {
                let boundaries = if port.is_static_visual(member)? {
                    Vec::new()
                } else {
                    v.boundaries
                };
                let grid_sha256 = format!("{:x}", Sha256::digest(serde_json::to_vec(&boundaries)?));
                let duration = boundaries.last().map(|t| {
                    let (a, b) = t.parts();
                    [a.to_string(), b.to_string()]
                });
                let declared = MediaFormat::Rgb24 {
                    width: v.width.to_string(),
                    height: v.height.to_string(),
                    frames: boundaries.len().saturating_sub(1).to_string(),
                    grid_sha256,
                    duration,
                };
                (
                    ObjectVersion::Visual(VisualVersion {
                        key: reference,
                        resource: Self::resource_name(&port, member),
                        width: v.width,
                        height: v.height,
                        boundaries,
                        sha256: digest(&decoded.digest)?,
                    }),
                    declared,
                )
            }
        };
        let actual = MediaIdentity {
            container_sha256: port.container_sha256().to_owned(),
            decoded_sha256: decoded.digest,
            stream: member.stream.to_string(),
            channel: member.channel.map(|n| n.to_string()),
            format,
        };
        if actual != identity {
            return Err(tom_media::Error::Replaced.into());
        }
        Ok((object, Self::media_binding(path, &port, member)))
    }

    pub fn import_text_exchange(
        &mut self,
        access: Access,
        expected: Revision,
        doc: &Document,
        proofs: &[BindingProof],
        cancel: &Cancel,
    ) -> Result<Revision> {
        access.require(Access::Full)?;
        if self.project.query().revision() != expected {
            return Err(Error::Conflict);
        }
        if proofs.len() > 1024 {
            return Err(Error::invalid("proof budget"));
        }
        let mut indexed = BTreeMap::new();
        for proof in proofs {
            if proof.document != doc.digest
                || proof.host != self.project.issuer()
                || proof.issued.elapsed() > Duration::from_secs(120)
                || indexed.insert(proof.record.as_str(), proof).is_some()
            {
                return Err(Error::Denied);
            }
        }
        let mut objects = BTreeMap::new();
        let mut evidence = BTreeMap::new();
        let mut placed = Vec::new();
        let mut canonical = Vec::new();
        let mut remaining = self.native_binding_byte_limit()?;
        let mut edits = Vec::with_capacity(doc.len() + 1);
        for row in doc.rows() {
            cancel.check()?;
            match row? {
                Row::Text {
                    id,
                    reference,
                    origin,
                    ..
                } => {
                    objects.insert(id.clone(), reference);
                    let value = TextVersion::new(
                        reference,
                        doc.text(&id)?,
                        origin.unwrap_or(TextOrigin::Unspecified),
                    )?;
                    edits.push(Edit::AdmitObject(ObjectVersion::Text(value)));
                }
                Row::Media {
                    id,
                    reference,
                    identity,
                    ..
                } => {
                    let proof = indexed.remove(id.as_str()).ok_or(Error::Denied)?;
                    objects.insert(id.clone(), reference);
                    if matches!(identity.format, MediaFormat::Native { .. }) {
                        let binding = self.checked_native_media(
                            reference,
                            &identity,
                            &proof.file,
                            proof.assume_sdr,
                            remaining,
                            cancel,
                        )?;
                        remaining = remaining
                            .checked_sub(binding.object.signal.byte_len()?)
                            .ok_or(tom_media::Error::Limit)?;
                        edits.push(Edit::AdmitObject(ObjectVersion::Media(Box::new(
                            binding.object.clone(),
                        ))));
                        let path = binding.path();
                        canonical.push((binding, path));
                    } else {
                        let (value, binding) =
                            self.checked_tom_media(doc, &id, &proof.file, cancel)?;
                        edits.push(Edit::AdmitObject(value));
                        placed.push((reference, binding));
                    }
                }
                Row::Evidence {
                    id,
                    actor,
                    method,
                    detail,
                } => {
                    evidence.insert(
                        id,
                        Evidence {
                            actor,
                            method,
                            detail: detail.unwrap_or_else(|| "declared evidence".into()),
                        },
                    );
                }
                _ => {}
            }
        }
        if !indexed.is_empty() {
            return Err(Error::Denied);
        }
        let key = |id: &str| format!("tom:{}:{id}", doc.digest);
        let object = |id: &str| {
            objects
                .get(id)
                .copied()
                .ok_or_else(|| Error::invalid("object declaration"))
        };
        let source = |id: &str| {
            evidence
                .get(id)
                .cloned()
                .ok_or_else(|| Error::invalid("evidence declaration"))
        };
        let marker = || Evidence {
            actor: "tom.exchange".into(),
            method: "validated document".into(),
            detail: doc.digest.clone(),
        };
        let mut annotations = Vec::new();
        for row in doc.rows() {
            cancel.check()?;
            let (id, fact) = match row? {
                Row::Mapping {
                    id,
                    source: a,
                    target: b,
                    precision,
                    law,
                    boundaries,
                    evidence: e,
                } => (
                    id,
                    Fact::ContentMap(ContentMap {
                        source: Region {
                            object: object(&a.object)?,
                            range: a.content()?,
                        },
                        target: Region {
                            object: object(&b.object)?,
                            range: b.content()?,
                        },
                        precision: tom_exchange::precision(&precision)?,
                        law: tom_exchange::law(law.as_deref(), &boundaries)?,
                        evidence: source(&e)?,
                    }),
                ),
                Row::Relation {
                    id,
                    category,
                    endpoints,
                    evidence: e,
                } => {
                    let roles = endpoints
                        .into_iter()
                        .map(|ep| {
                            Ok(Role {
                                object: object(&ep.object)?,
                                role: ep.role,
                            })
                        })
                        .collect::<Result<Vec<_>>>()?;
                    let fact = if category == "provenance" {
                        let (inputs, outputs) =
                            roles.into_iter().partition(|r| r.role.starts_with("in."));
                        Fact::Provenance {
                            inputs,
                            outputs,
                            evidence: source(&e)?,
                        }
                    } else {
                        Fact::Association {
                            ends: roles,
                            predicate: category,
                            evidence: source(&e)?,
                        }
                    };
                    (id, fact)
                }
                Row::Property {
                    id,
                    owner,
                    schema,
                    value,
                    evidence: e,
                } => {
                    let owner = objects
                        .get(&owner)
                        .copied()
                        .map(AnnotationOwner::Object)
                        .unwrap_or_else(|| AnnotationOwner::Fact(key(&owner)));
                    annotations.push(Edit::PutFact {
                        id: key(&id),
                        fact: Box::new(Fact::Annotation {
                            owner,
                            schema,
                            value: serde_json::to_string(&value)?,
                            evidence: source(&e)?,
                        }),
                    });
                    continue;
                }
                Row::Extension { id, .. } => (
                    id.clone(),
                    Fact::Opaque {
                        document: doc.digest.clone(),
                        record: id,
                        evidence: marker(),
                    },
                ),
                _ => continue,
            };
            edits.push(Edit::PutFact {
                id: key(&id),
                fact: Box::new(fact),
            });
        }
        edits.extend(annotations);
        edits.push(Edit::PutFact {
            id: key("@document"),
            fact: Box::new(Fact::Opaque {
                document: doc.digest.clone(),
                record: "@document".into(),
                evidence: marker(),
            }),
        });
        cancel.check()?;
        self.check_canonical_budget(canonical.iter().map(|(binding, _)| &binding.object))?;
        let new_archive = self.archive_tom(doc)?;
        let paths = canonical
            .iter()
            .map(|(binding, path)| (&binding.object, path.as_path()))
            .collect::<Vec<_>>();
        let outcome =
            self.project
                .import_verified_canonical(expected, edits, placed, &paths, || {
                    cancel.check().map_err(|_| tom_core::Error::Cancelled)
                });
        if outcome.is_err()
            && let Some(path) = new_archive
        {
            fs::remove_file(path)?;
        }
        Ok(outcome?)
    }

    fn archive_tom(&self, doc: &Document) -> Result<Option<PathBuf>> {
        let path = self.project.exchange_path(&doc.digest)?;
        if path.exists() {
            if !path.symlink_metadata()?.file_type().is_file() {
                return Err(Error::Denied);
            }
            let existing = Document::open(File::open(&path)?)?;
            if existing.digest != doc.digest {
                return Err(Error::Conflict);
            }
            return Ok(None);
        }
        let (temporary, mut file) = temporary(&path)?;
        let result = (|| {
            doc.write_to(&mut file)?;
            file.sync_all()?;
            fs::hard_link(&temporary, &path)?;
            File::open(path.parent().ok_or(Error::Denied)?)?.sync_all()?;
            Ok::<_, Error>(())
        })();
        let _ = fs::remove_file(temporary);
        result.map(|()| Some(path))
    }

    pub fn export_text_exchange(
        &self,
        access: Access,
        digest: &str,
        out: impl Write,
    ) -> Result<()> {
        access.require(Access::Read)?;
        let q = self.project.query();
        if q.fact(&format!("tom:{digest}:@document")).is_none() {
            return Err(Error::invalid("document is not registered"));
        }
        let path = self.project.exchange_path(digest)?;
        if !path.symlink_metadata()?.file_type().is_file() {
            return Err(Error::Denied);
        }
        let doc = Document::open(File::open(path)?)?;
        if doc.digest != digest {
            return Err(Error::Conflict);
        }
        for row in doc.rows() {
            match row? {
                Row::Media { reference, .. } | Row::Text { reference, .. }
                    if q.object(&reference).is_none() =>
                {
                    return Err(Error::Conflict);
                }
                row if matches!(
                    row,
                    Row::Mapping { .. }
                        | Row::Relation { .. }
                        | Row::Property { .. }
                        | Row::Extension { .. }
                ) && q
                    .fact(&format!("tom:{digest}:{}", row.id().unwrap()))
                    .is_none() =>
                {
                    return Err(Error::Conflict);
                }
                _ => {}
            }
        }
        Ok(doc.write_to(out)?)
    }

    fn open_handle(&mut self, access: Access, doc: Document) -> Result<Value> {
        let state = &mut self.exchange_state;
        state
            .docs
            .retain(|_, handle| handle.last.elapsed() < Duration::from_secs(120));
        if state.docs.len() >= 16
            || state.docs.values().map(|x| x.doc.byte_len()).sum::<usize>()
                + state.uploads.values().map(|x| x.expected).sum::<usize>()
                + doc.byte_len()
                > 256 * 1024 * 1024
        {
            return Err(Error::invalid("document staging budget"));
        }
        let handle = nonce()?;
        let result = json!({"handle":handle,"digest":doc.digest,"rows":doc.len(),"bytes":doc.byte_len(),"binding":"unverified"});
        state.docs.insert(
            handle,
            Handle {
                doc: Arc::new(doc),
                access,
                last: Instant::now(),
            },
        );
        Ok(result)
    }
    fn handle(&mut self, access: Access, req: &Value) -> Result<Arc<Document>> {
        let handle = self
            .exchange_state
            .docs
            .get_mut(field(req, "handle")?)
            .ok_or_else(|| Error::invalid("document handle"))?;
        if handle.access != access || handle.last.elapsed() >= Duration::from_secs(120) {
            return Err(Error::Denied);
        }
        handle.last = Instant::now();
        Ok(handle.doc.clone())
    }

    pub(super) fn content_call(
        &mut self,
        access: Access,
        op: &str,
        req: &Value,
        cancel: &Cancel,
    ) -> Result<Value> {
        cancel.check()?;
        let minimum = match op {
            "text_exchange_verify_binding"
            | "text_exchange_import"
            | "text_exchange_export"
            | "text_exchange_create"
            | "relation_edit_mapped"
            | "composite_render" => Access::Full,
            "relation_get"
            | "relation_mappings"
            | "relation_sync_status"
            | "relation_project"
            | "relation_project_page"
            | "relation_edit_mapped_full"
            | "placement_timeline_at"
            | "composite_ungroup_plan" => Access::Query,
            _ => Access::Read,
        };
        access.require(minimum)?;
        match op {
            "text_exchange_open" => {
                let file = File::open(read_path(&self.resources, field(req, "file")?)?)?;
                let doc = Document::open_checked(file, || {
                    cancel.check().map_err(|_| tom_exchange::Error::Cancelled)
                })?;
                self.open_handle(access, doc)
            }
            "text_exchange_page" => {
                let doc = self.handle(access, req)?;
                let range = req
                    .get("range")
                    .map(|v| serde_json::from_value(v.clone()))
                    .transpose()?;
                Ok(json!(
                    doc.page(
                        req.get("from")
                            .and_then(Value::as_u64)
                            .unwrap_or(0)
                            .try_into()
                            .map_err(|_| Error::invalid("page cursor"))?,
                        req.get("limit")
                            .and_then(Value::as_u64)
                            .unwrap_or(256)
                            .try_into()
                            .map_err(|_| Error::invalid("page limit"))?,
                        req.get("owner").and_then(Value::as_str),
                        range.as_ref()
                    )?
                ))
            }
            "text_exchange_select" => {
                let doc = self.handle(access, req)?;
                let ids: Vec<String> = val(req, "ids")?;
                self.open_handle(access, doc.select(&ids)?)
            }
            "text_exchange_close" => {
                self.handle(access, req)?;
                self.exchange_state
                    .docs
                    .remove(field(req, "handle")?)
                    .ok_or_else(|| Error::invalid("document handle"))?;
                Ok(json!({"closed":true}))
            }
            "text_exchange_verify_binding" => {
                let doc = self.handle(access, req)?;
                let proof = self.verify_text_exchange_binding_with_sdr(
                    access,
                    &doc,
                    field(req, "record")?,
                    field(req, "file")?,
                    req.get("assume_sdr")
                        .map(|value| value.as_bool().ok_or_else(|| Error::invalid("assume_sdr")))
                        .transpose()?
                        .unwrap_or(false),
                    cancel,
                )?;
                self.exchange_state
                    .proofs
                    .retain(|_, p| p.issued.elapsed() < Duration::from_secs(120));
                if self.exchange_state.proofs.len() >= 1024 {
                    return Err(Error::invalid("proof budget"));
                }
                let id = nonce()?;
                self.exchange_state.proofs.insert(id.clone(), proof);
                Ok(json!({"proof":id,"ttl_seconds":120}))
            }
            "text_exchange_import" => {
                let doc = self.handle(access, req)?;
                let ids: Vec<String> = val(req, "proofs")?;
                if ids.len() > 1024 {
                    return Err(Error::invalid("proof budget"));
                }
                let proofs = ids
                    .iter()
                    .map(|id| {
                        self.exchange_state
                            .proofs
                            .get(id)
                            .cloned()
                            .ok_or(Error::Denied)
                    })
                    .collect::<Result<Vec<_>>>()?;
                Ok(
                    json!({"revision":self.import_text_exchange(access,revision(req)?,&doc,&proofs,cancel)?}),
                )
            }
            "text_exchange_create" => {
                let path = output_path(&self.outputs, field(req, "file")?)?;
                let (tmp, mut file) = temporary(&path)?;
                let result = (|| {
                    self.write_text_exchange_selection(
                        access,
                        field(req, "document")?,
                        &val::<Vec<String>>(req, "maps")?,
                        &val::<Vec<ObjectRef>>(req, "texts")?,
                        &mut file,
                        cancel,
                    )?;
                    file.sync_all()?;
                    let doc = Document::open(File::open(&tmp)?)?;
                    cancel.check()?;
                    fs::hard_link(&tmp, &path)?;
                    Ok::<_, Error>(json!({"written":true,"digest":doc.digest,"rows":doc.len()}))
                })();
                let _ = fs::remove_file(tmp);
                result
            }
            "text_exchange_export" => {
                let path = output_path(&self.outputs, field(req, "file")?)?;
                let (tmp, mut file) = temporary(&path)?;
                let result = (|| {
                    self.export_text_exchange(access, field(req, "digest")?, &mut file)?;
                    file.sync_all()?;
                    fs::hard_link(&tmp, path)?;
                    Ok::<_, Error>(json!({"written":true}))
                })();
                let _ = fs::remove_file(tmp);
                result
            }
            "text_exchange_upload_begin" => {
                self.exchange_state
                    .uploads
                    .retain(|_, v| v.last.elapsed() < Duration::from_secs(120));
                let expected = val::<usize>(req, "bytes")?;
                let used = self
                    .exchange_state
                    .docs
                    .values()
                    .map(|v| v.doc.byte_len())
                    .sum::<usize>()
                    + self
                        .exchange_state
                        .uploads
                        .values()
                        .map(|v| v.expected)
                        .sum::<usize>();
                if expected == 0
                    || expected > tom_exchange::MAX_DOCUMENT
                    || used + expected > 256 * 1024 * 1024
                    || self.exchange_state.uploads.len() >= 4
                {
                    return Err(Error::invalid("upload budget"));
                }
                let id = nonce()?;
                let (path, file) = temporary(&std::env::temp_dir().join("tom-upload"))?;
                self.exchange_state.uploads.insert(
                    id.clone(),
                    Upload {
                        access,
                        path,
                        file,
                        bytes: 0,
                        expected,
                        last: Instant::now(),
                    },
                );
                Ok(json!({"upload":id,"max_chunk":262144}))
            }
            "text_exchange_upload_chunk" => {
                let id = field(req, "upload")?;
                let state = self
                    .exchange_state
                    .uploads
                    .get_mut(id)
                    .ok_or_else(|| Error::invalid("upload handle"))?;
                let hex = field(req, "hex")?;
                if state.access != access {
                    return Err(Error::Denied);
                }
                if state.last.elapsed() >= Duration::from_secs(120)
                    || val::<usize>(req, "offset")? != state.bytes
                    || hex.is_empty()
                    || hex.len() % 2 != 0
                    || hex.len() > 524288
                    || state.bytes + hex.len() / 2 > state.expected
                    || !hex.is_ascii()
                {
                    return Err(Error::invalid("chunk bounds or offset"));
                }
                let data = (0..hex.len())
                    .step_by(2)
                    .map(|i| {
                        u8::from_str_radix(&hex[i..i + 2], 16)
                            .map_err(|_| Error::invalid("chunk hex"))
                    })
                    .collect::<Result<Vec<_>>>()?;
                state.file.write_all(&data)?;
                state.bytes += data.len();
                state.last = Instant::now();
                Ok(json!({"offset":state.bytes}))
            }
            "text_exchange_upload_finish" => {
                self.authorize_upload(access, req)?;
                let state = self
                    .exchange_state
                    .uploads
                    .remove(field(req, "upload")?)
                    .ok_or_else(|| Error::invalid("upload handle"))?;
                if state.bytes != state.expected || state.last.elapsed() >= Duration::from_secs(120)
                {
                    return Err(Error::invalid("incomplete upload"));
                }
                let doc = Document::open_checked(File::open(&state.path)?, || {
                    cancel.check().map_err(|_| tom_exchange::Error::Cancelled)
                })?;
                if doc.digest != field(req, "digest")? {
                    return Err(Error::Conflict);
                }
                self.open_handle(access, doc)
            }
            "text_exchange_upload_cancel" => {
                self.authorize_upload(access, req)?;
                self.exchange_state
                    .uploads
                    .remove(field(req, "upload")?)
                    .ok_or_else(|| Error::invalid("upload handle"))?;
                Ok(json!({"cancelled":true}))
            }
            "relation_get" => Ok(json!(self.project.query().fact(field(req, "id")?))),
            "relation_sync_status" => {
                Ok(json!({"live":self.project.query().sync_is_live(field(req,"id")?)}))
            }
            "composite_render" => self.render_composite(access, req, cancel),
            "placement_timeline_at" => Ok(json!(
                self.project
                    .query()
                    .timeline_at(field(req, "domain")?, val(req, "time")?)?
            )),
            "composite_ungroup_plan" => Ok(json!(
                self.project
                    .query()
                    .ungroup(field(req, "placement")?, field(req, "prefix")?)?
            )),
            "relation_mappings"
            | "relation_project"
            | "relation_edit_mapped"
            | "relation_project_page"
            | "relation_edit_mapped_full" => self.mapping_request(access, op, req),
            _ => Err(Error::invalid("R3 operation")),
        }
    }

    fn authorize_upload(&self, access: Access, req: &Value) -> Result<()> {
        let upload = self
            .exchange_state
            .uploads
            .get(field(req, "upload")?)
            .ok_or_else(|| Error::invalid("upload handle"))?;
        if upload.access != access {
            return Err(Error::Denied);
        }
        Ok(())
    }

    pub fn render_composite(&self, access: Access, req: &Value, cancel: &Cancel) -> Result<Value> {
        access.require(Access::Full)?;
        let query = self.project.query();
        if revision(req)? != query.revision() {
            return Err(Error::Conflict);
        }
        let key = val(req, "object")?;
        let end = val(req, "end")?;
        let Some(ObjectVersion::Composite(composite)) = query.object(&key) else {
            return Err(Error::invalid("Composite Object required"));
        };
        let mut tracks = CompositeTracks::default();
        tracks.collect(&query, composite, Time::ZERO, end, cancel)?;
        let stereo = tracks.channels.iter().any(Option::is_some);
        if stereo && tracks.channels.iter().any(Option::is_none) {
            return Err(Error::invalid("mixed stereo and unassigned audio routes"));
        }
        let channels: Vec<_> = tracks.channels.into_iter().flatten().collect();
        self.render_uses(
            req,
            &tracks.audio,
            &tracks.visual,
            &channels,
            &tracks.subtitles,
            cancel,
        )
    }

    fn mapping_request(&mut self, _access: Access, op: &str, req: &Value) -> Result<Value> {
        let q = self.project.query();
        let object = val(req, "object")?;
        let range = req
            .get("range")
            .map(|v| serde_json::from_value(v.clone()))
            .transpose()?;
        if op == "relation_mappings" {
            let cursor = req
                .get("cursor")
                .filter(|v| !v.is_null())
                .map(|v| serde_json::from_value(v.clone()))
                .transpose()?;
            let limit = req
                .get("limit")
                .and_then(Value::as_u64)
                .unwrap_or(256)
                .try_into()
                .map_err(|_| Error::invalid("limit"))?;
            let mut page = q.mappings(object, range.as_ref(), limit, cursor.as_ref())?;
            let mut bytes = 1024;
            let mut count = 0;
            for entry in &page.entries {
                bytes += serde_json::to_vec(entry)?.len() + 1;
                if bytes > tom_exchange::MAX_PAGE {
                    break;
                }
                count += 1;
            }
            if count < page.entries.len() {
                let (id, reverse, _) = page.entries[count - 1];
                page.next = Some(tom_core::RelationCursor {
                    revision: q.revision(),
                    object,
                    range,
                    id: id.into(),
                    reverse,
                });
                page.entries.truncate(count);
            }
            return Ok(json!(page));
        }
        let range: ContentRange = range.ok_or_else(|| Error::invalid("selection required"))?;
        let precision = val(req, "precision")?;
        if op == "relation_project_page" {
            let cursor = req
                .get("cursor")
                .filter(|value| !value.is_null())
                .map(|value| serde_json::from_value(value.clone()))
                .transpose()?;
            let rows = q.mappings(object, Some(&range), 512, cursor.as_ref())?;
            let next = rows.next.clone();
            let page = project_selection(rows.entries, &range, precision)?;
            return Ok(json!({"revision": q.revision(), "segments": page.segments, "next": next}));
        }
        let mut rows = q.mappings(object, Some(&range), 1024, None)?;
        let mut entries = rows.entries;
        if op == "relation_edit_mapped_full" {
            _access.require(Access::Full)?;
            #[cfg(unix)]
            let limit = self.production.policy.max_index_bytes;
            #[cfg(not(unix))]
            let limit = 64 * 1024 * 1024;
            let mut bytes = 0u64;
            for entry in &entries {
                bytes = bytes
                    .checked_add(serde_json::to_vec(entry)?.len() as u64)
                    .filter(|bytes| *bytes <= limit)
                    .ok_or(tom_core::Error::ResourceLimit)?;
            }
            while let Some(next) = rows.next {
                rows = q.mappings(object, Some(&range), 1024, Some(&next))?;
                for entry in &rows.entries {
                    bytes = bytes
                        .checked_add(serde_json::to_vec(entry)?.len() as u64)
                        .filter(|bytes| *bytes <= limit)
                        .ok_or(tom_core::Error::ResourceLimit)?;
                }
                entries.extend(rows.entries);
            }
        } else if rows.next.is_some() {
            return Err(Error::invalid("selection spans too many mappings"));
        }
        let projection = project_selection(entries, &range, precision)?;
        if op == "relation_project" {
            return Ok(json!(projection));
        }
        let expected = revision(req)?;
        if expected != q.revision() {
            return Err(Error::Conflict);
        }
        let (left, right) = q
            .operation_placements(field(req, "binding")?, "place-mapped")
            .ok_or(tom_core::Error::StaleBinding)?;
        let (source, target) = if object == left.spec.object {
            (left, right)
        } else if object == right.spec.object {
            (right, left)
        } else {
            return Err(Error::Denied);
        };
        let includes = |scope: Option<&ContentRange>, requested: &ContentRange| {
            scope.is_none_or(|s| s.intersection(requested).as_ref() == Some(requested))
        };
        let domain = field(req, "domain")?.to_owned();
        if target.spec.domain != domain
            || !includes(source.spec.source.as_ref(), &range)
            || projection.segments.iter().any(|s| {
                s.target.object != target.spec.object
                    || !includes(target.spec.source.as_ref(), &s.target.range)
            })
        {
            return Err(Error::Denied);
        }
        if projection.gaps
            || projection.conflict
            || projection.insufficient
            || projection.segments.is_empty()
        {
            return Err(tom_core::Error::InsufficientPrecision.into());
        }
        let prefix = field(req, "prefix")?;
        let edits = projection
            .segments
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let position = match (q.domain(&domain), &s.target.range) {
                    (
                        Some(tom_core::Domain::Timeline),
                        ContentRange::AudioSamples { start, end },
                    ) => {
                        let (rate, _) = q
                            .object(&s.target.object)
                            .and_then(ObjectVersion::audio_shape)
                            .ok_or_else(|| Error::invalid("audio target"))?;
                        let rate = i64::from(rate);
                        tom_core::Position::Time(Span::new(
                            Time::new(
                                i64::try_from(*start).map_err(|_| Error::invalid("extent"))?,
                                rate,
                            )?,
                            Time::new(
                                i64::try_from(*end).map_err(|_| Error::invalid("extent"))?,
                                rate,
                            )?,
                        )?)
                    }
                    (
                        Some(tom_core::Domain::Timeline),
                        ContentRange::VisualFrames { start, end },
                    ) => {
                        let (_, _, grid) = q
                            .object(&s.target.object)
                            .and_then(ObjectVersion::visual_shape)
                            .ok_or_else(|| Error::invalid("Visual target"))?;
                        let a = *grid
                            .get(*start as usize)
                            .ok_or_else(|| Error::invalid("Visual frame"))?;
                        let b = *grid
                            .get(*end as usize)
                            .ok_or_else(|| Error::invalid("Visual frame"))?;
                        tom_core::Position::Time(Span::new(a, b)?)
                    }
                    (Some(tom_core::Domain::Timeline), ContentRange::VisualTime(span)) => {
                        tom_core::Position::Time(*span)
                    }
                    _ => {
                        return Err(Error::invalid(
                            "mapped placement requires a supported Timeline coordinate",
                        ));
                    }
                };
                Ok(Edit::CreatePlacement {
                    id: format!("{prefix}-{i}"),
                    spec: tom_core::PlacementSpec {
                        domain: domain.clone(),
                        object: s.target.object,
                        source: Some(s.target.range.clone()),
                        position,
                    },
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let revision = self.project.commit(expected, edits)?;
        if op == "relation_edit_mapped_full" {
            return Ok(json!({"revision":revision,"segment_count":projection.segments.len()}));
        }
        Ok(json!({"revision":revision,"segments":projection.segments}))
    }
}

#[derive(Default)]
struct CompositeTracks {
    audio: Vec<(tom_core::Use, i32)>,
    channels: Vec<Option<usize>>,
    visual: Vec<(tom_core::Use, u32, u32)>,
    subtitles: Vec<(Span, String)>,
    subtitle_bytes: usize,
}

impl CompositeTracks {
    fn collect(
        &mut self,
        query: &tom_core::Query<'_>,
        composite: &tom_core::CompositeSpec,
        origin: Time,
        end: Time,
        cancel: &Cancel,
    ) -> Result<()> {
        if composite.domain != tom_core::Domain::Timeline {
            return Err(Error::invalid(
                "finite rendering requires a Timeline composite",
            ));
        }
        for member in &composite.members {
            cancel.check()?;
            let tom_core::Position::Time(position) = member.position else {
                return Err(Error::invalid("Timeline member position"));
            };
            let target = Span::new(
                origin.checked_add(position.start())?,
                origin.checked_add(position.end())?,
            )?;
            if position.start() < Time::ZERO || target.end() > end {
                return Err(Error::invalid("Composite member outside declared extent"));
            }
            let duration = target.length()?;
            let from_zero = || Span::new(Time::ZERO, duration);
            let usage = |source| tom_core::Use {
                object: member.object,
                source,
                target,
            };
            match query
                .object(&member.object)
                .ok_or(tom_core::Error::MissingReference)?
            {
                ObjectVersion::Composite(child) => {
                    self.collect(query, child, target.start(), target.end(), cancel)?
                }
                ObjectVersion::Audio(audio) => {
                    if self.audio.len() >= 8 {
                        return Err(Error::invalid("audio layer budget"));
                    }
                    let time = |n: u64| {
                        Time::new(
                            i64::try_from(n).map_err(|_| tom_core::Error::Overflow)?,
                            i64::from(audio.pcm.sample_rate),
                        )
                    };
                    let source = match &member.source {
                        Some(ContentRange::AudioSamples { start, end }) => {
                            Span::new(time(*start)?, time(*end)?)?
                        }
                        None => from_zero()?,
                        _ => return Err(Error::invalid("Audio member range")),
                    };
                    self.audio.push((usage(source), 1000));
                    self.channels.push(match member.role.as_str() {
                        "audio" => None,
                        "left" => Some(0),
                        "right" => Some(1),
                        _ => return Err(Error::invalid("Audio render role")),
                    });
                }
                ObjectVersion::Visual(visual) => {
                    if self.visual.len() >= 8 || member.role != "picture" {
                        return Err(Error::invalid("Visual render role or layer budget"));
                    }
                    let source = match &member.source {
                        Some(ContentRange::VisualFrames { start, end }) => Span::new(
                            visual.boundaries[*start as usize],
                            visual.boundaries[*end as usize],
                        )?,
                        Some(ContentRange::VisualTime(span)) => *span,
                        None => from_zero()?,
                        _ => {
                            return Err(Error::invalid(
                                "Visual member requires time or frame extent",
                            ));
                        }
                    };
                    self.visual.push((usage(source), 0, 0));
                }
                ObjectVersion::Media(_) | ObjectVersion::Original(_) => {
                    return Err(Error::invalid(
                        "native media requires the general compositor",
                    ));
                }
                ObjectVersion::Text(text) => {
                    if member.role != "subtitle" {
                        return Err(Error::invalid("Text render role"));
                    }
                    let value = match &member.source {
                        Some(ContentRange::TextScalars { start, end }) => {
                            text.select(*start, *end)?
                        }
                        None => text.content()?,
                        _ => return Err(Error::invalid("Text member range")),
                    };
                    self.subtitle_bytes += value.len();
                    if self.subtitles.len() >= 1024 || self.subtitle_bytes > 1024 * 1024 {
                        return Err(Error::invalid("subtitle budget"));
                    }
                    self.subtitles.push((target, value.to_owned()));
                }
            }
        }
        Ok(())
    }
}

#[derive(Serialize)]
struct Segment {
    id: String,
    source: ContentRange,
    target: Region,
}
#[derive(Serialize)]
struct Projection {
    segments: Vec<Segment>,
    gaps: bool,
    conflict: bool,
    insufficient: bool,
}

fn project_selection(
    rows: Vec<(&str, bool, &tom_core::ContentMap)>,
    selection: &ContentRange,
    precision: tom_core::PrecisionKind,
) -> Result<Projection> {
    let mut segments: Vec<Segment> = Vec::new();
    let mut insufficient = false;
    let mut seen = std::collections::BTreeSet::new();
    for (id, reverse, map) in rows {
        let (src, dst) = if reverse {
            (&map.target, &map.source)
        } else {
            (&map.source, &map.target)
        };
        let Some(intersection) = src.range.intersection(selection) else {
            continue;
        };
        if map.precision != precision {
            insufficient = true;
            continue;
        }
        let projected = match map.project(&intersection, reverse) {
            Ok(value) => value,
            Err(tom_core::Error::InsufficientPrecision) => {
                insufficient = true;
                continue;
            }
            Err(e) => return Err(e.into()),
        };
        let target = Region {
            object: dst.object,
            range: projected,
        };
        if !seen.insert((target.object, intersection.clone(), target.range.clone())) {
            continue;
        }
        segments.push(Segment {
            id: id.into(),
            source: intersection,
            target,
        });
    }
    let conflict = if matches!(selection, ContentRange::VisualPixels { .. }) {
        segments.iter().enumerate().any(|(index, segment)| {
            segments[..index].iter().any(|prior| {
                prior.target.object == segment.target.object
                    && prior.source.overlaps(&segment.source)
            })
        })
    } else {
        // Intersections share one source axis. Compare adjacent source intervals
        // for each target after sorting so a long query remains proportional to its output.
        let mut source_order = segments.iter().collect::<Vec<_>>();
        source_order.sort_unstable_by(|a, b| {
            a.target
                .object
                .cmp(&b.target.object)
                .then_with(|| a.source.cmp(&b.source))
        });
        source_order.windows(2).any(|pair| {
            pair[0].target.object == pair[1].target.object
                && pair[0].source.overlaps(&pair[1].source)
        })
    };
    let gaps = if let Some((a, b)) = selection.ordinals() {
        let mut covered: Vec<_> = segments
            .iter()
            .filter_map(|s| s.source.ordinals())
            .collect();
        covered.sort_unstable();
        let mut cursor = a;
        for (start, end) in covered {
            if start > cursor {
                break;
            }
            cursor = cursor.max(end);
        }
        cursor < b
    } else if let ContentRange::VisualTime(span) = selection {
        let mut covered: Vec<_> = segments
            .iter()
            .filter_map(|s| match s.source {
                ContentRange::VisualTime(t) => Some((t.start(), t.end())),
                _ => None,
            })
            .collect();
        covered.sort_unstable();
        let mut cursor = span.start();
        for (start, end) in covered {
            if start > cursor {
                break;
            }
            cursor = cursor.max(end);
        }
        cursor < span.end()
    } else {
        !segments.iter().any(|s| &s.source == selection)
    };
    segments.sort_by(|a, b| {
        a.source
            .ordinals()
            .cmp(&b.source.ordinals())
            .then_with(|| a.id.cmp(&b.id))
    });
    Ok(Projection {
        segments,
        gaps,
        conflict,
        insufficient: insufficient && gaps,
    })
}

fn nonce() -> Result<String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| Error::invalid("temporary identity"))?;
    Ok(format!("{:032x}", u128::from_be_bytes(bytes)))
}
fn temporary(target: &Path) -> Result<(PathBuf, File)> {
    let path = target.with_file_name(format!(".tom-r3-{}.pending", nonce()?));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    Ok((path.clone(), options.open(&path)?))
}
