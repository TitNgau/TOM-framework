#![forbid(unsafe_code)]

use serde::Deserialize;
use serde_json::{Value, json};
use std::{error::Error, fs::File, path::Path, process::ExitCode};
use tom_core::{Edit, ObjectRef, PromptOrigin, PromptRef, PromptVersion, PropertyRef, Revision};
use tom_local::{Project, hex_digest, inspect_pcm};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Selection {
    property: PropertyRef,
    prompt: PromptRef,
    pointer: Option<String>,
}

const USAGE: &str = "tom init DIR
tom init DIR --compact-history
tom compact-history-copy SOURCE DESTINATION
tom inspect ID VERSION RESOURCE PCM SAMPLE_RATE
tom apply DIR EDITS.json [EXPECTED_REVISION]
tom bind DIR ID VERSION PCM
tom show DIR ID VERSION DESCRIPTION USE
tom verify DIR ID VERSION
tom undo DIR
tom redo DIR
tom migrate-copy SOURCE DESTINATION MAPPING.json
tom sdk-serve SOCKET DIR RESOURCES OUTPUTS EXTENSIONS
tom sdk-serve SOCKET DIR RESOURCES OUTPUTS EXTENSIONS --device-output UID [--output-peak MAX]
tom sdk-call SOCKET";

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
        ["init", dir] => publish(&mut Project::create(dir)?),
        ["init", dir, "--compact-history"] => publish(&mut Project::create_compact(dir)?),
        ["compact-history-copy", source, destination] => {
            let revision =
                Project::compact_history_copy(Path::new(source), Path::new(destination))?;
            Ok(json!({"saved_revision":revision}))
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
        ["inspect", id, version, resource, pcm, rate] => {
            let audio = inspect_pcm(key(id, version)?, *resource, pcm, rate.parse()?)?;
            Ok(
                json!({ "audio": audio, "sha256": hex_digest(&audio.sha256), "format": "mono s16le" }),
            )
        }
        ["apply", dir, batch] => apply(dir, batch, None),
        ["apply", dir, batch, expected] => apply(dir, batch, Some(expected.parse()?)),
        ["migrate-copy", source, destination, mapping] => {
            let selections: Vec<Selection> = serde_json::from_reader(File::open(mapping)?)?;
            let revision =
                Project::migrate_copy(Path::new(source), Path::new(destination), |query| {
                    selections
                        .into_iter()
                        .map(|selection| {
                            let property = selection.property;
                            let text = if let Some(pointer) = selection.pointer {
                                if !pointer.is_empty() && !pointer.starts_with('/') {
                                    return Err(tom_core::Error::InvalidFormat.into());
                                }
                                let old = query
                                    .open_properties()
                                    .find(|record| {
                                        record.key == property
                                            && record.representation
                                                == tom_sdk::exchange::REPRESENTATION
                                    })
                                    .ok_or(tom_core::Error::MissingReference)?;
                                let doc: Value = serde_json::from_str(&old.value)
                                    .map_err(|_| tom_core::Error::InvalidFormat)?;
                                doc["payload"]
                                    .pointer(&pointer)
                                    .and_then(Value::as_str)
                                    .ok_or(tom_core::Error::InvalidFormat)?
                                    .to_owned()
                            } else {
                                query
                                    .property(&property)
                                    .ok_or(tom_core::Error::MissingReference)?
                                    .text
                                    .clone()
                            };
                            Ok(Edit::RegisterPrompt(PromptVersion {
                                key: selection.prompt,
                                text,
                                origin: PromptOrigin::Legacy { property },
                            }))
                        })
                        .collect()
                })?;
            Ok(json!({"saved_revision":revision}))
        }
        ["bind", dir, id, version, pcm] => {
            let mut project = Project::open(dir)?;
            project.bind_pcm(&key(id, version)?, pcm)?;
            publish(&mut project)
        }
        ["show", dir, id, version, description, usage] => {
            let project = Project::open(dir)?;
            let query = project.query();
            let audio = query
                .audio(&key(id, version)?)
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
        ["verify", dir, id, version] => {
            let project = Project::open(dir)?;
            let digest = project.verify_pcm(&key(id, version)?)?;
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
    let session = tom_sdk::Session::open(
        Project::open(project)?,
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
            let catalog = tom_sdk::f6_local_qualifications()?;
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

fn key(id: &str, version: &str) -> Result<ObjectRef> {
    Ok(ObjectRef::new(id, version.parse()?)?)
}

fn apply(dir: &str, batch: &str, expected: Option<Revision>) -> Result<Value> {
    let edits: Vec<Edit> = serde_json::from_reader(File::open(Path::new(batch))?)?;
    let mut project = Project::open(dir)?;
    let revision = expected.unwrap_or_else(|| project.query().revision());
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
        "current_revision": revision.to_string(),
        "saved_revision": project.saved_revision().map(|saved| saved.to_string()),
        "sequence": revision.sequence(),
        "history": project.history_depth(),
    })
}
