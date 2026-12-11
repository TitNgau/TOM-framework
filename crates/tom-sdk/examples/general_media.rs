//! In-process reference consumer. All authority mutations use the public SDK.
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{Read, Seek, SeekFrom, Write},
    path::Path,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};
use tom_core::{
    ContentRange, Edit, ObjectRef, Revision, Time,
    computation::{
        ComputationRecord::{Configuration as C, Definition as D, Use},
        ComputationRef, Configuration, ObjectInput, Parameter, UseSpec,
    },
};
use tom_local::Project;
use tom_sdk::{
    Access, Cancel, Member, Session,
    general::{
        Alpha, AudioBackend, AudioBackendInfo, AudioBackendJob, AudioBuiltin, AudioFormat,
        AudioSignal, Budget, Clipping, Color, DecodeRequest, FiniteSource, ImportRequest,
        MediaProvider, MediaStream, PixelFormat, ProviderInfo, Rounding, SampleFormat, Signal,
        SourceEvidence, SourceInfo, TaskState, TaskStatus, VisualSignal,
    },
};

const EDITOR: Access = Access::Full;
const READER: Access = Access::Read;

struct Bytes;
struct SignalBytes {
    source: SourceInfo,
    data: Vec<u8>,
    visual: bool,
}
impl MediaProvider for Bytes {
    fn info(&self) -> ProviderInfo {
        ProviderInfo {
            id: "example.native".into(),
            interpretation_version: "1".into(),
            containers: vec!["example-pcm".into(), "example-rgba".into()],
            audio: vec![SampleFormat::S16Le],
            formats: vec![PixelFormat::Rgba8],
            native_seek: false,
        }
    }

    fn bind(
        &self,
        file: &Path,
        _scratch: &Path,
        max_bytes: u64,
        cancel: &Cancel,
    ) -> tom_media::Result<Box<dyn FiniteSource>> {
        cancel.check()?;
        let mut data = Vec::new();
        File::open(file)?.take(4097).read_to_end(&mut data)?;
        if data.len() > 4096 || data.len() as u64 > max_bytes {
            return Err(tom_media::Error::Limit);
        }
        let visual = file.extension().is_some_and(|ext| ext == "rgba");
        Ok(Box::new(SignalBytes {
            source: SourceInfo {
                container: if visual {
                    "example-rgba"
                } else {
                    "example-pcm"
                }
                .into(),
                sha256: Sha256::digest(&data).into(),
                streams: vec![MediaStream {
                    stream: 0,
                    codec: if visual { "rgba8" } else { "pcm_s16le" }.into(),
                    source_start: None,
                    time_base: if visual {
                        None
                    } else {
                        Some(Time::new(1, 48000)?)
                    },
                    channel_count: (!visual).then_some(1),
                    channel_layout: (!visual).then_some("mono".into()),
                }],
            },
            data,
            visual,
        }))
    }
}
impl FiniteSource for SignalBytes {
    fn info(&self) -> &SourceInfo {
        &self.source
    }
    fn scratch_bytes(&self) -> u64 {
        0
    }
    fn decode(
        &self,
        request: DecodeRequest,
        output: &mut dyn Write,
        cancel: &Cancel,
    ) -> tom_media::Result<(Signal, SourceEvidence)> {
        cancel.check()?;
        let channel = (!self.visual).then_some(0);
        if request.member != (Member { stream: 0, channel })
            || (self.visual && self.data.len() != 16 * 16 * 4)
            || !self.data.len().is_multiple_of(2)
        {
            return Err(tom_media::Error::Unsupported("example stream or extent"));
        }
        let signal = if self.visual {
            Signal::Visual(VisualSignal {
                width: 16,
                height: 16,
                pixels: PixelFormat::Rgba8,
                rotation: 0,
                color: Color {
                    primaries: Some("bt709".into()),
                    transfer: Some("iec61966-2-1".into()),
                    matrix: Some("gbr".into()),
                    range: Some("pc".into()),
                    alpha: Alpha::Straight,
                    interpretation: Some("fixture declares straight sRGB".into()),
                },
                boundaries: vec![],
            })
        } else {
            Signal::Audio(AudioSignal {
                format: AudioFormat {
                    sample: SampleFormat::S16Le,
                    valid_bits: 16,
                    rate: 48_000,
                },
                frames: (self.data.len() / 2) as u64,
            })
        };
        output.write_all(&self.data)?;
        Ok((
            signal,
            SourceEvidence {
                provider: "example.native".into(),
                implementation: "1".into(),
                container: self.source.container.clone(),
                container_sha256: self.source.sha256,
                stream: self.source.streams[0].clone(),
                channel,
                role: (!self.visual).then_some("mono".into()),
                interpretation: "fixture bytes as supplied".into(),
            },
        ))
    }
}

/// An independently implemented bounded kernel installed through the same public SDK.
struct Negate;
impl AudioBackend for Negate {
    fn info(&self) -> AudioBackendInfo {
        AudioBackendInfo {
            id: "example.negate".into(),
            version: "2".into(),
        }
    }

    fn run(&self, job: AudioBackendJob<'_>) -> tom_media::Result<AudioSignal> {
        let [mut input] = <[_; 1]>::try_from(job.inputs)
            .map_err(|_| tom_media::Error::Unsupported("one input"))?;
        if job.format != input.signal.format
            || job.format.sample != SampleFormat::S16Le
            || !job.parameters.is_empty()
            || job.rounding != Rounding::Exact
            || job.clipping != Clipping::Reject
        {
            return Err(tom_media::Error::Unsupported("exact S16 negate contract"));
        }
        let block = job.budget.block_frames as usize;
        if block as u64 * 2 > job.budget.working_bytes {
            return Err(tom_media::Error::Limit);
        }
        let frames = input.range.end - input.range.start;
        input.data.seek(SeekFrom::Start(input.range.start * 2))?;
        let mut raw = vec![0; 2 * block];
        let mut done = 0u64;
        while done < frames {
            job.cancel.check()?;
            let count = (frames - done).min(block as u64) as usize;
            input.data.read_exact(&mut raw[..count * 2])?;
            let (samples, _) = raw[..count * 2].as_chunks_mut::<2>();
            for bytes in samples {
                let n = i16::from_le_bytes(*bytes)
                    .checked_neg()
                    .ok_or_else(|| tom_media::Error::Invalid("negate would clip".into()))?;
                bytes.copy_from_slice(&n.to_le_bytes());
            }
            job.output.write_all(&raw[..count * 2])?;
            done += count as u64;
            (job.progress)(done);
        }
        Ok(AudioSignal {
            format: job.format,
            frames,
        })
    }
}

fn wait(session: &Session, id: &str) -> Result<TaskStatus, Box<dyn std::error::Error>> {
    let end = Instant::now() + Duration::from_secs(240);
    loop {
        let report = session.media_task(EDITOR, id)?;
        match report.state {
            TaskState::Ready | TaskState::Committed => return Ok(report),
            TaskState::Running if Instant::now() < end => thread::sleep(Duration::from_millis(3)),
            _ => return Err(format!("{id}: {report:?}").into()),
        }
    }
}
fn expected(session: &Session) -> Revision {
    session.project().query().revision()
}
fn configured_audio(
    session: &mut Session,
    source: ObjectRef,
    external: bool,
) -> Result<ComputationRef, Box<dyn std::error::Error>> {
    let Signal::Audio(audio) = session.media_object(READER, &source)?.signal else {
        return Err("expected Audio source".into());
    };
    let key = || session.project().new_object_ref().map(ComputationRef);
    use tom_core::computation::{Body, Implementation};
    let kind = if external {
        AudioBuiltin::Copy
    } else {
        AudioBuiltin::Gain
    };
    let mut definition = kind.definition(key()?, audio.format, audio.format)?;
    let mut parameters = BTreeMap::new();
    if external {
        let info = Negate.info();
        definition.body = Body::Implementation(Implementation {
            id: info.id,
            version: info.version,
            artifact: None,
        });
    } else {
        parameters.insert("factor".into(), Parameter::Rational(Time::new(1, 2)?));
    }
    let configuration = Configuration {
        key: key()?,
        definition: definition.key,
        resources: vec![],
        parameters,
    };
    let usage = UseSpec {
        key: key()?,
        configuration: configuration.key,
        inputs: BTreeMap::from([(
            "in".into(),
            ObjectInput {
                object: source,
                range: Some(ContentRange::AudioSamples {
                    start: u64::from(external),
                    end: audio.frames,
                }),
            },
        )]),
        outputs: std::collections::BTreeSet::from(["out".into()]),
        at: None,
    };
    let key = usage.key;
    let edits = [D(definition), C(configuration), Use(usage)]
        .into_iter()
        .map(|item| Edit::RegisterComputation(Box::new(item)))
        .collect::<Vec<_>>();
    session.call(
        EDITOR,
        &json!({"op":"edit", "expected":expected(session), "edits":edits}),
    )?;
    Ok(key)
}

fn verify(session: &Session, key: ObjectRef) -> Result<Value, Box<dyn std::error::Error>> {
    let descriptor = session.media_object(READER, &key)?;
    let mut file = File::open(session.media_read_path(READER, &key)?)?;
    let mut hash = Sha256::new();
    std::io::copy(&mut file, &mut hash)?;
    assert_eq!(<[u8; 32]>::from(hash.finalize()), descriptor.sha256);
    let mut first = Vec::new();
    session
        .open_media_range(READER, &key, 0..1, &Cancel::default())?
        .read_to_end(&mut first)?;
    Ok(
        json!({"object":key, "sha256":tom_local::hex_digest(&descriptor.sha256), "range_bytes":first.len()}),
    )
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let base = std::env::args_os()
        .nth(1)
        .ok_or("general_media FIXTURE_DIRECTORY")?;
    let base = Path::new(&base);
    let resources = base.join("resources");
    let project_path = base.join("project");
    if std::env::args().nth(2).as_deref() == Some("add-visual") {
        let mut session = Session::open(Project::open(&project_path)?, &resources, base, base)?;
        session.add_media_provider(Arc::new(Bytes))?;
        session.start_media_import(
            EDITOR,
            "external-rgba",
            ImportRequest {
                provider: "example.native".into(),
                file: "independent.rgba".into(),
                decode: DecodeRequest {
                    member: Member {
                        stream: 0,
                        channel: None,
                    },
                    assume_sdr: false,
                },
                budget: Budget::default(),
            },
        )?;
        wait(&session, "external-rgba")?;
        let result = session.commit_media_task(EDITOR, "external-rgba", expected(&session))?;
        session.call(EDITOR, &json!({"op":"save"}))?;
        fs::write(
            base.join("rust-visual.json"),
            serde_json::to_vec_pretty(&verify(&session, result.object)?)?,
        )?;
        return Ok(());
    }
    let mut session = Session::open(Project::create(&project_path)?, &resources, base, base)?;
    session.add_media_provider(Arc::new(Bytes))?;
    let mut entries = BTreeMap::new();
    for (id, file, provider) in [
        ("s16", "s16.wav", "ffmpeg-native"),
        ("s24", "s24.wav", "ffmpeg-native"),
        ("s32", "s32.wav", "ffmpeg-native"),
        ("f32", "f32.wav", "ffmpeg-native"),
        ("external", "external.pcm", "example.native"),
    ] {
        let start = Instant::now();
        let request = ImportRequest {
            provider: provider.into(),
            file: file.into(),
            decode: DecodeRequest {
                member: Member {
                    stream: 0,
                    channel: Some(0),
                },
                assume_sdr: false,
            },
            budget: Budget::default(),
        };
        session.start_media_import(EDITOR, id, request)?;
        wait(&session, id)?;
        let result = session.commit_media_task(EDITOR, id, expected(&session))?;
        entries.insert(
            id,
            json!({"object":result.object,"ms":start.elapsed().as_millis()}),
        );
    }
    session.add_audio_backend(Arc::new(Negate))?;
    assert_eq!(session.audio_backends(), [Negate.info()]);
    for (label, request) in [
        ("s24", "s24-gain"),
        ("f32", "f32-gain"),
        ("external", "external-negate"),
    ] {
        let input = serde_json::from_value(entries[label]["object"].clone())?;
        let usage = configured_audio(&mut session, input, label == "external")?;
        let start = Instant::now();
        session.start_registered_audio_computation(
            EDITOR,
            request,
            usage,
            Rounding::Exact,
            Clipping::Reject,
            Budget::default(),
        )?;
        wait(&session, request)?;
        let result = session.commit_media_task(EDITOR, request, expected(&session))?;
        entries.insert(
            request,
            json!({"object":result.object, "usage":usage, "ms":start.elapsed().as_millis()}),
        );
    }
    session.call(EDITOR, &json!({"op":"save"}))?;
    drop(session);

    let session = Session::open(Project::open(project_path)?, &resources, base, base)?;
    for entry in entries.values_mut() {
        let key = serde_json::from_value(entry["object"].clone())?;
        entry["verified"] = verify(&session, key)?;
    }
    fs::write(base.join("rust.json"), serde_json::to_vec_pretty(&entries)?)?;
    println!("{}", serde_json::to_string(&entries)?);
    Ok(())
}
