//! Independent computation packages and frozen runtime plans.
use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{Read, Write},
};
pub use tom_core::computation::*;
mod execute;
pub use execute::*;

pub const PACKAGE_LIMIT: usize = 8 * 1024 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Package {
    pub format: String,
    pub version: u32,
    /// Dependencies precede the composites that reference them.
    pub definitions: Vec<Definition>,
    pub configurations: Vec<Configuration>,
}

impl Package {
    pub fn read(input: impl Read) -> Result<Self> {
        let mut bytes = Vec::new();
        input
            .take(PACKAGE_LIMIT as u64 + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() > PACKAGE_LIMIT {
            return Err(tom_core::Error::ResourceLimit.into());
        }
        let checked: Strict = serde_json::from_slice(&bytes)?;
        let package: Self = serde_json::from_value(checked.0)?;
        package.validate()?;
        Ok(package)
    }

    pub fn write(&self, mut output: impl Write) -> Result<()> {
        self.validate()?;
        let bytes = serde_json::to_vec(self)?;
        if bytes.len() > PACKAGE_LIMIT {
            return Err(tom_core::Error::ResourceLimit.into());
        }
        output.write_all(&bytes)?;
        Ok(())
    }

    pub fn save(&self, destination: &std::path::Path, cancel: &crate::Cancel) -> Result<usize> {
        let mut bytes = Vec::new();
        self.write(&mut bytes)?;
        write_bytes(destination, &bytes, cancel)?;
        Ok(bytes.len())
    }

    pub fn validate(&self) -> Result<()> {
        if self.format != "tom.computation" || !matches!(self.version, 1 | 2) {
            return Err(Error::invalid("unsupported computation package"));
        }
        if self.definitions.is_empty()
            || self.definitions.len() > MAX_NODES
            || self.configurations.len() > MAX_NODES
        {
            return Err(tom_core::Error::ResourceLimit.into());
        }
        let mut definitions = BTreeMap::new();
        let mut keys = BTreeSet::new();
        let mut types = BTreeMap::new();
        for def in &self.definitions {
            if self.version == 1
                && def
                    .inputs
                    .values()
                    .chain(def.outputs.values())
                    .any(|port| matches!(port, Port::NativeAudio { .. }))
            {
                return Err(Error::invalid(
                    "native audio ports are outside .tomc version 1",
                ));
            }
            if !keys.insert(def.key) || types.insert(def.key.0.identity(), false) == Some(true) {
                return Err(Error::invalid(
                    "duplicate or inconsistent computation identity",
                ));
            }
            let defaults = Configuration {
                key: def.key,
                definition: def.key,
                parameters: Parameters::new(),
                resources: vec![],
            };
            compile(
                def,
                &defaults,
                |key| definitions.get(&key).copied(),
                &|| Ok(()),
            )?;
            definitions.insert(def.key, def);
        }
        for config in &self.configurations {
            if !keys.insert(config.key)
                || types.insert(config.key.0.identity(), true) == Some(false)
            {
                return Err(Error::invalid(
                    "duplicate or inconsistent computation identity",
                ));
            }
            compile(
                definitions
                    .get(&config.definition)
                    .copied()
                    .ok_or(tom_core::Error::MissingReference)?,
                config,
                |key| definitions.get(&key).copied(),
                &|| Ok(()),
            )?;
        }
        Ok(())
    }

    pub fn plan(&self, configuration: ComputationRef, cancel: &crate::Cancel) -> Result<Compiled> {
        self.validate()?;
        let index: BTreeMap<_, _> = self.definitions.iter().map(|d| (d.key, d)).collect();
        let config = self
            .configurations
            .iter()
            .find(|c| c.key == configuration)
            .ok_or(tom_core::Error::MissingReference)?;
        Ok(compile(
            index
                .get(&config.definition)
                .copied()
                .ok_or(tom_core::Error::MissingReference)?,
            config,
            |key| index.get(&key).copied(),
            &|| cancel.check().map_err(|_| tom_core::Error::Cancelled),
        )?)
    }
}

struct Strict(serde_json::Value);
impl<'de> Deserialize<'de> for Strict {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        use serde::de::{Error, MapAccess, SeqAccess, Visitor};
        use serde_json::Value;
        struct Check;
        impl<'de> Visitor<'de> for Check {
            type Value = Strict;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("JSON without duplicate object keys")
            }
            fn visit_unit<E: Error>(self) -> std::result::Result<Self::Value, E> {
                Ok(Strict(Value::Null))
            }
            fn visit_bool<E: Error>(self, x: bool) -> std::result::Result<Self::Value, E> {
                Ok(Strict(Value::Bool(x)))
            }
            fn visit_u64<E: Error>(self, x: u64) -> std::result::Result<Self::Value, E> {
                Ok(Strict(x.into()))
            }
            fn visit_f64<E: Error>(self, x: f64) -> std::result::Result<Self::Value, E> {
                serde_json::Number::from_f64(x)
                    .map(|n| Strict(Value::Number(n)))
                    .ok_or_else(|| E::custom("nonfinite number"))
            }
            fn visit_i64<E: Error>(self, x: i64) -> std::result::Result<Self::Value, E> {
                Ok(Strict(x.into()))
            }
            fn visit_str<E: Error>(self, x: &str) -> std::result::Result<Self::Value, E> {
                Ok(Strict(x.into()))
            }
            fn visit_seq<A: SeqAccess<'de>>(
                self,
                mut seq: A,
            ) -> std::result::Result<Self::Value, A::Error> {
                let mut values = vec![];
                while let Some(Strict(value)) = seq.next_element()? {
                    values.push(value);
                }
                Ok(Strict(Value::Array(values)))
            }
            fn visit_map<A: MapAccess<'de>>(
                self,
                mut entries: A,
            ) -> std::result::Result<Self::Value, A::Error> {
                let mut values = serde_json::Map::new();
                while let Some((k, Strict(v))) = entries.next_entry::<String, Strict>()? {
                    if values.insert(k, v).is_some() {
                        return Err(A::Error::custom("duplicate key"));
                    }
                }
                Ok(Strict(Value::Object(values)))
            }
        }
        d.deserialize_any(Check)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Native {
    Gain,
    Delay,
    Pulse,
    Mix,
    Split,
    Crossfade,
    Color,
    TextSlice,
    TextConcat,
}

impl Native {
    fn name(self) -> &'static str {
        match self {
            Self::Gain => "tom.gain.f32",
            Self::Delay => "tom.continuous.tapped-delay",
            Self::Pulse => "tom.pulse",
            Self::Mix => "tom.mix.aligned",
            Self::Split => "tom.split.audio",
            Self::Crossfade => "tom.crossfade.linear25",
            Self::Color => "tom.color.linear25",
            Self::TextSlice => "tom.text.scalar-slice",
            Self::TextConcat => "tom.text.concat",
        }
    }

    fn from_id(id: &str) -> Option<Self> {
        [
            Self::Gain,
            Self::Delay,
            Self::Pulse,
            Self::Mix,
            Self::Split,
            Self::Crossfade,
            Self::Color,
            Self::TextSlice,
            Self::TextConcat,
        ]
        .into_iter()
        .find(|native| native.name() == id)
    }

    /// Return the stock contract for a concrete port interpretation.
    pub fn definition(self, key: ComputationRef, format: Port) -> Result<Definition> {
        format.validate()?;
        let audio = matches!(format, Port::AudioMonoF32 { .. });
        let visual = matches!(format, Port::LinearRgba25 { .. });
        let text = format == Port::UnicodeScalars;
        let mut inputs = BTreeMap::new();
        let mut outputs = BTreeMap::from([("out".into(), format.clone())]);
        let mut parameters = BTreeMap::new();
        let mut state = StateContract::Stateless;
        let mut compare = Compare::Exact;
        let mut integer = |name: &str, unit: &str, default, lo, hi| {
            parameters.insert(
                name.into(),
                ParameterContract {
                    unit: unit.into(),
                    default: Parameter::Integer(default),
                    lower: Parameter::Integer(lo),
                    upper: Parameter::Integer(hi),
                },
            );
        };
        match self {
            Self::Gain if audio => {
                inputs.insert("in".into(), format.clone());
                integer("milli", "milli", 1000, -8000, 8000);
                compare = Compare::AbsoluteAudioPpm(1);
            }
            Self::Delay if audio => {
                inputs.insert("in".into(), format.clone());
                integer("frames", "sample", 1, 1, 192000);
                integer("milli", "milli", 0, -1000, 1000);
                state = StateContract::OriginReplay {
                    history_parameter: "frames".into(),
                    tail_parameter: "frames".into(),
                    lookahead: 0,
                };
                compare = Compare::AbsoluteAudioPpm(1);
            }
            Self::Pulse if audio => {
                integer("frames", "sample", 64, 1, 1_000_000);
                integer("amplitude", "s16le", 16384, -32768, 32767);
            }
            Self::Split if audio => {
                inputs.insert("in".into(), format.clone());
                outputs.insert("copy".into(), format.clone());
            }
            Self::Mix | Self::Crossfade | Self::TextConcat
                if (self == Self::Mix && audio)
                    || (self == Self::Crossfade && visual)
                    || (self == Self::TextConcat && text) =>
            {
                inputs.insert("a".into(), format.clone());
                inputs.insert("b".into(), format.clone());
                if self == Self::Mix {
                    compare = Compare::AbsoluteAudioPpm(1);
                }
            }
            Self::Color if visual => {
                for band in ["r", "g", "b"] {
                    integer(band, "rgba8", 0, 0, 255);
                }
                integer("a", "rgba8", 255, 0, 255);
            }
            Self::TextSlice if text => {
                inputs.insert("in".into(), format.clone());
                integer("start", "scalar", 0, 0, 8_388_608);
                integer("end", "scalar", 0, 0, 8_388_608);
            }
            _ => return Err(Error::invalid("native computation port type")),
        }
        Ok(Definition {
            key,
            inputs,
            outputs,
            parameters,
            resources: vec![],
            body: Body::Implementation(Implementation {
                id: self.name().into(),
                version: "1".into(),
                artifact: None,
            }),
            state,
            compare,
            bytes: 64 * 1024 + if self == Self::Delay { 192_000 * 4 } else { 0 },
        })
    }
}

/// A resource read is enabled only by a host-selected root and an explicit grant.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileInput {
    pub file: String,
    pub sha256: String,
    pub format: FileFormat,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum FileFormat {
    Text,
    MonoWav {
        stream: u32,
        channel: u32,
        start: u64,
        end: u64,
    },
    LinearFrames {
        width: u16,
        height: u16,
        bounds: Vec<tom_core::Time>,
        color: String,
        alpha: String,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum InputBinding {
    Inline(Data),
    File(FileInput),
    Object(ObjectInput),
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Request {
    pub inputs: BTreeMap<String, InputBinding>,
    pub grants: BTreeMap<String, String>,
    pub options: Options,
}

pub fn read_request(input: impl Read) -> Result<Request> {
    let mut bytes = Vec::new();
    input
        .take(PACKAGE_LIMIT as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > PACKAGE_LIMIT {
        return Err(tom_core::Error::ResourceLimit.into());
    }
    let checked: Strict = serde_json::from_slice(&bytes)?;
    Ok(serde_json::from_value(checked.0)?)
}

pub(crate) fn read_granted(
    root: &std::path::Path,
    file: &str,
    maximum: usize,
    sha256: &str,
    cancel: &crate::Cancel,
) -> Result<Vec<u8>> {
    digest(sha256)?;
    let path = crate::session::read_path(root, file)?;
    let mut reader = std::fs::File::open(path)?.take(maximum as u64 + 1);
    let mut bytes = vec![];
    let mut block = [0; 65536];
    loop {
        cancel.check()?;
        let count = reader.read(&mut block)?;
        if count == 0 {
            break;
        }
        bytes.extend_from_slice(&block[..count]);
    }
    if bytes.len() > maximum {
        return Err(tom_core::Error::ResourceLimit.into());
    }
    use sha2::{Digest, Sha256};
    if format!("{:x}", Sha256::digest(&bytes)) != sha256 {
        return Err(tom_media::Error::Replaced.into());
    }
    Ok(bytes)
}

pub(crate) fn file_input(
    root: &std::path::Path,
    input: FileInput,
    cancel: &crate::Cancel,
) -> Result<Data> {
    Ok(match input.format {
        FileFormat::Text => {
            let bytes = read_granted(
                root,
                &input.file,
                tom_core::MAX_TEXT_BYTES,
                &input.sha256,
                cancel,
            )?;
            Data::Text(std::sync::Arc::from(
                String::from_utf8(bytes).map_err(|_| Error::invalid("text input encoding"))?,
            ))
        }
        FileFormat::MonoWav {
            stream,
            channel,
            start,
            end,
        } => {
            digest(&input.sha256)?;
            let path = crate::session::read_path(root, &input.file)?;
            let provider = tom_media::Ffmpeg::default().bind(&path, Some(&input.sha256), cancel)?;
            let member = tom_media::Member {
                stream,
                channel: Some(channel),
            };
            provider_audio(&provider, member, start, end, cancel)?
        }
        FileFormat::LinearFrames {
            width,
            height,
            bounds,
            color,
            alpha,
        } => {
            let port = Port::LinearRgba25 { width, height };
            port.validate()?;
            let bytes = read_granted(
                root,
                &input.file,
                100 * usize::from(width) * usize::from(height),
                &input.sha256,
                cancel,
            )?;
            Data::Visual {
                width,
                height,
                bounds,
                color,
                alpha,
                frames: std::sync::Arc::new(bytes),
            }
        }
    })
}

pub(crate) fn provider_audio(
    provider: &tom_media::BoundFile,
    member: tom_media::Member,
    start: u64,
    end: u64,
    cancel: &crate::Cancel,
) -> Result<Data> {
    use tom_media::Provider;
    let actual = provider.identity(member, cancel)?;
    let tom_media::Format::Audio(audio) = actual.format else {
        return Err(Error::invalid("required audio member"));
    };
    let count = end
        .checked_sub(start)
        .filter(|n| *n > 0 && *n <= 1_000_000 && end <= audio.samples)
        .ok_or(tom_core::Error::IncompatibleRange)? as usize;
    let mut source = provider.audio(member, start..end, audio.rate, cancel)?;
    let mut samples = Vec::with_capacity(count);
    let mut block = [0i16; 4096];
    while samples.len() < count {
        cancel.check()?;
        let take = (count - samples.len()).min(block.len());
        let n = source.read(&mut block[..take])?;
        if n == 0 || n > take {
            return Err(Error::invalid("short provider read"));
        }
        samples.extend(block[..n].iter().map(|n| f32::from(*n) / 32768.0));
    }
    Ok(Data::Audio {
        rate: audio.rate,
        samples: std::sync::Arc::new(samples),
    })
}

pub(crate) fn resources(
    root: &std::path::Path,
    plan: &Compiled,
    grants: BTreeMap<String, String>,
    cancel: &crate::Cancel,
) -> Result<BTreeMap<String, Vec<u8>>> {
    if !plan.resources.keys().eq(grants.keys()) {
        return Err(Error::Denied);
    }
    grants
        .into_iter()
        .map(|(id, file)| {
            let proof = &plan.resources[&id];
            Ok((
                id,
                read_granted(root, &file, proof.max_bytes as usize, &proof.sha256, cancel)?,
            ))
        })
        .collect()
}

pub fn run_package(
    package: &Package,
    config: ComputationRef,
    request: Request,
    root: &std::path::Path,
    cancel: &crate::Cancel,
) -> Result<Outcome> {
    let root = root.canonicalize()?;
    if !root.is_dir() {
        return Err(Error::Denied);
    }
    let plan = package.plan(config, cancel)?;
    let grants = resources(&root, &plan, request.grants, cancel)?;
    let inputs = request
        .inputs
        .into_iter()
        .map(|(name, input)| {
            Ok((
                name,
                match input {
                    InputBinding::Inline(data) => data,
                    InputBinding::File(input) => file_input(&root, input, cancel)?,
                    InputBinding::Object(_) => {
                        return Err(Error::invalid(
                            "Object input requires an authority revision",
                        ));
                    }
                },
            ))
        })
        .collect::<Result<_>>()?;
    Prepared::new(
        plan,
        inputs,
        grants,
        request.options,
        None,
        Implementations::default(),
        cancel,
    )?
    .run(new_run_id()?, cancel, |_, _| {})
}
