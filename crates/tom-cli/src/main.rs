#![forbid(unsafe_code)]

use serde_json::{Value, json};
use std::{error::Error, fs::File, io::Read, path::Path, process::ExitCode};
use tom_core::{
    Edit, ObjectRef, ObjectVersion, PlacementCursor, Revision, TextOrigin, TextVersion,
};
use tom_local::{Project, hex_digest, inspect_pcm};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

const USAGE: &str = "tom --version
tom init DIR
tom status DIR
tom fork SOURCE DESTINATION
tom new-ref DIR [PREVIOUS_REF]
tom text DIR FILE AUTHOR [PREVIOUS_REF]
tom text-slice DIR REF START END
tom media DIR RESOURCE_ROOT FILE STREAM CHANNEL_OR_DASH [PREVIOUS_REF]
tom media-samples DIR RESOURCE_ROOT REF START END
tom media-frame DIR RESOURCE_ROOT REF [INDEX]
tom object DIR REF [--retained]
tom property DIR ID VERSION
tom placement DIR ID
tom placements DIR DOMAIN [LIMIT [CURSOR_JSON]]
tom inspect REF RESOURCE PCM SAMPLE_RATE
tom apply DIR EDITS.json [EXPECTED_REVISION]
tom bind DIR REF PCM
tom show DIR REF DESCRIPTION USE
tom verify DIR REF
tom undo DIR
tom redo DIR
tom general-export-mkv DIR OUTPUTS REQUEST_JSON
tom general-export-wav DIR OUTPUTS REQUEST_JSON
  Native media host policy for exports and sdk-serve: TOM_MEDIA_POLICY_FILE=POLICY.json
tom sdk-serve SOCKET DIR RESOURCES OUTPUTS EXTENSIONS
tom sdk-serve SOCKET DIR RESOURCES OUTPUTS EXTENSIONS --device-output UID [--output-peak MAX]
tom sdk-call SOCKET
tom computation-read PACKAGE
tom computation-pack INPUT OUTPUT
tom computation-builtin NATIVE REF PORT_JSON
tom computation-run PACKAGE CONFIG REQUEST RESOURCE_ROOT
tom computation-run PACKAGE CONFIG REQUEST RESOURCE_ROOT OUTPUT_PORT OUTPUT_FILE";

fn main() -> ExitCode {
    match run(&std::env::args().skip(1).collect::<Vec<_>>()) {
        Ok(output) => {
            println!("{output:#}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("tom: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run(arguments: &[String]) -> Result<Value> {
    let args: Vec<&str> = arguments.iter().map(String::as_str).collect();
    match args.as_slice() {
        ["--help"] => Ok(json!({ "usage": USAGE })),
        ["--version"] => Ok(json!({"version": env!("CARGO_PKG_VERSION")})),
        ["general-export-mkv", directory, outputs, request] => {
            let out = Path::new(outputs);
            let session = open_media_session(directory, out, out, out)?;
            let command = serde_json::from_reader(File::open(request)?)?;
            let bytes =
                session.export_mkv(tom_sdk::Access::Full, command, &tom_sdk::Cancel::default())?;
            Ok(json!({"bytes": bytes.to_string()}))
        }

        ["general-export-wav", directory, outputs, request] => {
            let out = Path::new(outputs);
            let session = open_media_session(directory, out, out, out)?;
            let command = serde_json::from_reader(File::open(request)?)?;
            let bytes =
                session.export_wav(tom_sdk::Access::Full, command, &tom_sdk::Cancel::default())?;
            Ok(json!({"bytes": bytes.to_string()}))
        }

        ["computation-builtin", kind, key, format] => {
            let kind: tom_sdk::computation::Native = serde_json::from_value(json!(kind))?;
            Ok(json!(
                kind.definition(key.parse()?, serde_json::from_str(format)?)?
            ))
        }
        ["computation-read", file] => Ok(json!(tom_sdk::computation::Package::read(File::open(
            file
        )?)?)),
        ["computation-pack", source, output] => {
            let package = tom_sdk::computation::Package::read(File::open(source)?)?;
            let bytes = package.save(Path::new(output), &tom_sdk::Cancel::default())?;
            Ok(json!({"bytes":bytes}))
        }
        ["computation-run", package, config, request, resources]
        | ["computation-run", package, config, request, resources, _, _] => {
            use tom_sdk::computation::{Package, read_request, run_package, write_output};
            let package = Package::read(File::open(package)?)?;
            let request = read_request(File::open(request)?)?;
            let cancel = tom_sdk::Cancel::default();
            let result = run_package(
                &package,
                config.parse()?,
                request,
                Path::new(resources),
                &cancel,
            )?;
            if let [port, output] = &args[5..] {
                write_output(
                    result.outputs.get(*port).ok_or("unknown output port")?,
                    Path::new(output),
                    &cancel,
                )?;
            }
            Ok(json!({"receipt":result.receipt}))
        }
        ["init", dir] => publish(&mut Project::create(dir)?),
        ["status", dir] => Ok(status(&Project::open(dir)?)),
        ["fork", source, destination] => Ok(status(&Project::open(source)?.fork(destination)?)),
        ["new-ref", dir] | ["new-ref", dir, ..] if args.len() <= 3 => {
            let project = Project::open(dir)?;
            Ok(json!({"key": next_ref(&project, args.get(2).copied())?}))
        }
        ["text", dir, file, author] | ["text", dir, file, author, _] => {
            let mut project = Project::open(dir)?;
            let key = next_ref(&project, args.get(4).copied())?;
            let mut bytes = Vec::new();
            let max = tom_core::MAX_TEXT_BYTES;
            File::open(file)?
                .take(max as u64 + 1)
                .read_to_end(&mut bytes)?;
            if bytes.len() > max {
                return Err(tom_core::Error::ResourceLimit.into());
            }
            let text = TextVersion::new(
                key,
                String::from_utf8(bytes)?,
                TextOrigin::Human {
                    author: (*author).into(),
                },
            )?;
            let edit = Edit::RegisterObject(ObjectVersion::Text(text));
            project.commit(project.query().revision(), [edit])?;
            Ok(json!({"key":key,"status":publish(&mut project)?}))
        }
        ["text-slice", dir, reference, start, end] => {
            let project = Project::open(dir)?;
            let query = project.query();
            let text = query
                .text_version(&reference.parse()?)
                .ok_or(tom_core::Error::MissingReference)?;
            Ok(json!({"text":text.select(start.parse()?, end.parse()?)?}))
        }
        ["media", dir, resources, file, stream, channel]
        | ["media", dir, resources, file, stream, channel, _] => {
            let project = Project::open(dir)?;
            let key = next_ref(&project, args.get(6).copied())?;
            let expected = project.query().revision();
            let root = Path::new(resources);
            let mut session = tom_sdk::Session::open(project, root, root, root)?;
            let member = tom_sdk::Member {
                stream: stream.parse()?,
                channel: if *channel == "-" {
                    None
                } else {
                    Some(channel.parse()?)
                },
            };
            let receipt = session.register_media(
                tom_sdk::Access::Full,
                expected,
                Some(key),
                file,
                member,
                &tom_sdk::Cancel::default(),
            )?;
            let mut project = session.into_project();
            Ok(json!({"key":key,"media":receipt,"status":publish(&mut project)?}))
        }
        ["media-samples", dir, resources, reference, start, end] => {
            let root = Path::new(resources);
            let mut session = tom_sdk::Session::open(Project::open(dir)?, root, root, root)?;
            Ok(session.call(
                tom_sdk::Access::Read,
                &json!({
                    "op":"samples","key":reference.parse::<ObjectRef>()?,
                    "start":start.parse::<u64>()?,"end":end.parse::<u64>()?
                }),
            )?)
        }
        ["media-frame", dir, resources, reference]
        | ["media-frame", dir, resources, reference, _] => {
            let root = Path::new(resources);
            let session = tom_sdk::Session::open(Project::open(dir)?, root, root, root)?;
            let index = args.get(4).map(|index| index.parse()).transpose()?;
            Ok(json!(session.media_frame(
                tom_sdk::Access::Read,
                &reference.parse()?,
                index,
                &tom_sdk::Cancel::default()
            )?))
        }
        ["object", dir, reference] | ["object", dir, reference, "--retained"] => {
            let project = Project::open(dir)?;
            let query = project.query();
            let key = reference.parse()?;
            let value = if args.len() == 4 {
                query.retained_object(&key)
            } else {
                query.object(&key)
            };
            Ok(json!(value.ok_or(tom_core::Error::MissingReference)?))
        }
        ["property", dir, id, version] => {
            let project = Project::open(dir)?;
            let query = project.query();
            let key = tom_core::PropertyRef::new(*id, version.parse()?)?;
            Ok(json!(
                query
                    .owned_property(&key)
                    .ok_or(tom_core::Error::MissingReference)?
            ))
        }
        ["placement", dir, id] => {
            let project = Project::open(dir)?;
            Ok(json!(
                project
                    .query()
                    .placement(id)
                    .ok_or(tom_core::Error::MissingReference)?
            ))
        }
        ["placements", dir, domain]
        | ["placements", dir, domain, _]
        | ["placements", dir, domain, _, _] => {
            let project = Project::open(dir)?;
            let limit = args
                .get(3)
                .map(|param| param.parse())
                .transpose()?
                .unwrap_or(256);
            let snapshot = project
                .saved_revision()
                .ok_or(tom_core::Error::InvalidCheckpoint)?;
            let query = project.query();
            let cursor = args
                .get(4)
                .map(|parameter| -> Result<PlacementCursor> {
                    let mut value: Value = serde_json::from_str(parameter)?;
                    let published = value
                        .get("revision")
                        .and_then(Value::as_str)
                        .ok_or(tom_core::Error::Conflict)?;
                    if published.parse::<Revision>()? != snapshot {
                        return Err(tom_core::Error::Conflict.into());
                    }
                    value["revision"] = json!(query.revision());
                    Ok(serde_json::from_value(value)?)
                })
                .transpose()?;
            let mut page = json!(query.placements(domain, limit, cursor.as_ref())?);
            page["revision"] = json!(snapshot);
            if !page["next"].is_null() {
                page["next"]["revision"] = json!(snapshot);
            }
            Ok(page)
        }
        #[cfg(unix)]
        ["sdk-serve", socket, project, resources, outputs, extensions] => {
            serve(socket, project, resources, outputs, extensions, None)
        }
        #[cfg(all(feature = "coreaudio", target_os = "macos", target_arch = "aarch64"))]
        [
            "sdk-serve",
            socket,
            project,
            resources,
            outputs,
            extensions,
            "--device-output",
            uid,
        ] => serve(
            socket,
            project,
            resources,
            outputs,
            extensions,
            Some((uid, None)),
        ),
        #[cfg(all(feature = "coreaudio", target_os = "macos", target_arch = "aarch64"))]
        [
            "sdk-serve",
            socket,
            project,
            resources,
            outputs,
            extensions,
            "--device-output",
            uid,
            "--output-peak",
            peak,
        ] => serve(
            socket,
            project,
            resources,
            outputs,
            extensions,
            Some((uid, Some(peak.parse()?))),
        ),
        #[cfg(unix)]
        ["sdk-call", socket] => {
            use std::io::Read;
            let token = std::env::var("TOM_SDK_TOKEN")?;
            let mut bytes = Vec::new();
            std::io::stdin()
                .take(4 * 1024 * 1024 + 1)
                .read_to_end(&mut bytes)?;
            if bytes.len() > 4 * 1024 * 1024 {
                return Err("request budget".into());
            }
            let request = serde_json::from_slice(&bytes)?;
            Ok(tom_sdk::transport::call(
                Path::new(socket),
                &token,
                request,
            )?)
        }
        ["inspect", reference, resource, pcm, rate] => {
            let audio = inspect_pcm(reference.parse()?, *resource, pcm, rate.parse()?)?;
            Ok(
                json!({ "audio": audio, "sha256": hex_digest(&audio.sha256), "format": "mono s16le" }),
            )
        }
        ["apply", dir, batch] => apply(dir, batch, None),
        ["apply", dir, batch, expected] => apply(dir, batch, Some(expected.parse()?)),
        ["bind", dir, reference, pcm] => {
            let mut project = Project::open(dir)?;
            project.bind_pcm(&reference.parse()?, pcm)?;
            publish(&mut project)
        }
        ["show", dir, reference, description, usage] => {
            let project = Project::open(dir)?;
            let query = project.query();
            let audio = query
                .audio(&reference.parse()?)
                .ok_or(tom_core::Error::MissingReference)?;
            Ok(json!({
                "status": status(&project),
                "audio": audio,
                "sha256": hex_digest(&audio.sha256),
                "usage": query.usage(usage).ok_or(tom_core::Error::MissingReference)?,
                "description": query.description(description).ok_or(tom_core::Error::MissingReference)?,
                "projection": query.project(description, usage)?,
            }))
        }
        ["verify", dir, reference] => {
            let project = Project::open(dir)?;
            let digest = project.verify_pcm(&reference.parse()?)?;
            Ok(json!({ "status": status(&project), "sha256": hex_digest(&digest) }))
        }
        [action @ ("undo" | "redo"), dir] => {
            let mut project = Project::open(dir)?;
            let expected = project.query().revision();
            if *action == "undo" {
                project.undo(expected)?;
            } else {
                project.redo(expected)?;
            }
            publish(&mut project)
        }
        _ => Err(USAGE.into()),
    }
}

fn open_media_session(
    project: &str,
    resources: &Path,
    outputs: &Path,
    extensions: &Path,
) -> Result<tom_sdk::Session> {
    const MAX_POLICY_BYTES: u64 = 16 * 1024;
    let policy = if let Some(path) = std::env::var_os("TOM_MEDIA_POLICY_FILE") {
        let mut json = Vec::new();
        File::open(path)?
            .take(MAX_POLICY_BYTES + 1)
            .read_to_end(&mut json)?;
        if json.len() as u64 > MAX_POLICY_BYTES {
            return Err("native media host policy exceeds 16 KiB".into());
        }
        serde_json::from_slice(&json)?
    } else {
        tom_sdk::general::MediaPolicy::default()
    };
    let checkpoint_policy = if let Some(path) = std::env::var_os("TOM_PROJECT_POLICY_FILE") {
        let mut json = Vec::new();
        File::open(path)?
            .take(MAX_POLICY_BYTES + 1)
            .read_to_end(&mut json)?;
        if json.len() as u64 > MAX_POLICY_BYTES {
            return Err("project host policy exceeds 16 KiB".into());
        }
        serde_json::from_slice(&json)?
    } else {
        tom_local::ProjectPolicy::default()
    };
    let session = tom_sdk::Session::open_with_media_policy(
        Project::open_with_policy(project, checkpoint_policy)?,
        resources,
        outputs,
        extensions,
        policy,
    )?;
    #[cfg(unix)]
    let session = configure_production(session)?;
    Ok(session)
}

#[cfg(unix)]
fn configure_production(mut session: tom_sdk::Session) -> Result<tom_sdk::Session> {
    let worker = production_adapter("TOM_PRODUCTION_READER", "tom-frame-reader");
    let policy = if let Some(path) = std::env::var_os("TOM_PRODUCTION_POLICY_FILE") {
        let mut json = Vec::new();
        File::open(path)?.take(16_385).read_to_end(&mut json)?;
        if json.len() > 16_384 {
            return Err("production media host policy exceeds 16 KiB".into());
        }
        serde_json::from_slice(&json)?
    } else {
        tom_sdk::production::ProductionPolicy::default()
    };
    let ffprobe = std::env::var_os("TOM_PRODUCTION_FFPROBE")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| "ffprobe".into());
    let ffmpeg = std::env::var_os("TOM_PRODUCTION_FFMPEG")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| "ffmpeg".into());
    session.configure_production(
        policy,
        std::sync::Arc::new(tom_sdk::production::FfmpegOriginal::new(
            ffprobe,
            "ffprobe-cli-v1",
        )),
        ffmpeg,
        worker,
    )?;
    if let Some(writer) = production_adapter("TOM_PRODUCTION_MP3_WRITER", "tom-mp3-writer") {
        session.configure_mp3_writer(writer)?;
    }
    Ok(session)
}

#[cfg(unix)]
fn production_adapter(variable: &str, filename: &str) -> Option<std::path::PathBuf> {
    std::env::var_os(variable)
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::current_exe()
                .ok()
                .map(|path| path.with_file_name(filename))
                .filter(|path| path.is_file())
        })
}

#[cfg(unix)]
fn serve(
    socket: &str,
    project: &str,
    resources: &str,
    outputs: &str,
    extensions: &str,
    device: Option<(&str, Option<f32>)>,
) -> Result<Value> {
    let tokens = tom_sdk::transport::Tokens {
        editor: std::env::var("TOM_SDK_EDITOR")?,
        reader: std::env::var("TOM_SDK_READER")?,
        observer: std::env::var("TOM_SDK_OBSERVER")?,
    };
    let session = open_media_session(
        project,
        Path::new(resources),
        Path::new(outputs),
        Path::new(extensions),
    )?;
    #[cfg(all(feature = "coreaudio", target_os = "macos", target_arch = "aarch64"))]
    let session = {
        let mut session = session;
        if let Some((uid, peak)) = device {
            let id = tom_sdk::device::EndpointId {
                adapter: "tom.coreaudio.hal".into(),
                uid: uid.into(),
            };
            let catalog = tom_sdk::reference_device_qualifications()?;
            if let Some(peak) = peak {
                session.enable_device_output_with_peak(id, peak, catalog)?;
            } else {
                session.enable_device_output(id, catalog)?;
            }
        }
        session
    };
    #[cfg(not(all(feature = "coreaudio", target_os = "macos", target_arch = "aarch64")))]
    let _ = device;
    tom_sdk::transport::serve(Path::new(socket), session, &tokens)?;
    Ok(json!({"stopped":true}))
}

fn next_ref(project: &Project, previous: Option<&str>) -> Result<ObjectRef> {
    if let Some(reference) = previous {
        Ok(project.next_object_ref(reference.parse::<ObjectRef>()?.identity())?)
    } else {
        Ok(project.new_object_ref()?)
    }
}

fn apply(dir: &str, batch: &str, expected: Option<Revision>) -> Result<Value> {
    const LIMIT: u64 = 16 * 1024 * 1024;
    let mut bytes = Vec::new();
    File::open(batch)?.take(LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > LIMIT {
        return Err(tom_core::Error::ResourceLimit.into());
    }
    let edits: Vec<Edit> = serde_json::from_slice(&bytes)?;
    let mut project = Project::open(dir)?;
    let revision = project.query().revision();
    if let Some(expected) = expected
        && expected != revision
        && project.saved_revision() != Some(expected)
    {
        return Err(tom_core::Error::Conflict.into());
    }
    project.commit(revision, edits)?;
    publish(&mut project)
}

fn publish(project: &mut Project) -> Result<Value> {
    project.save()?;
    Ok(status(project))
}

fn status(project: &Project) -> Value {
    let revision = project.query().revision();
    json!({
        "issuer": project.issuer(),
        "current_revision": revision.to_string(),
        "saved_revision": project.saved_revision().map(|saved| saved.to_string()),
        "sequence": revision.sequence(),
        "history": project.history_depth(),
    })
}
