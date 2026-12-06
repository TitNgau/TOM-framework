//! Versioned local code resources and bounded visual adapter frames.
use crate::{Error, Result, exchange::token, extension::Extension};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, DirBuilder, File},
    io::Read,
    path::{Path, PathBuf},
    time::Duration,
};
use tom_core::{Span, Time};
use tom_media::Cancel;

pub(crate) const MAX_BATCH_BYTES: usize = 96 * 1024 * 1024;
pub(crate) const MAX_OUTPUT_FRAMES: u64 = 3600;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Asset {
    file: String,
    sha256: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Resource {
    name: String,
    mime: String,
    asset: Asset,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ComponentRef {
    pub file: String,
    pub sha256: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Instance {
    pub id: String,
    pub version: String,
    pub component: ComponentRef,
    pub parameters: Value,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Layer {
    pub instance: Instance,
    pub target: Span,
    pub offset: Time,
    pub x: u32,
    pub y: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    id: String,
    version: String,
    width: u32,
    height: u32,
    grid_us: u64,
    duration_us: u64,
    engine: String,
    entry: Asset,
    resources: Vec<Resource>,
}

pub(crate) struct Component {
    manifest: Manifest,
    digest: String,
    root: PathBuf,
}

pub(crate) struct Batch {
    pub width: u32,
    pub height: u32,
    pub frames: Vec<Vec<u8>>,
    pub receipt: Value,
}

pub(crate) struct OverlayBatch {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    pub frames: BTreeMap<u64, Vec<u8>>,
    pub receipt: Value,
}

impl Component {
    pub fn open(root: &Path, reference: &ComponentRef) -> Result<Self> {
        let path = super::session::read_path(root, &reference.file)?;
        let data = read_bounded(&path, 64 * 1024)?;
        let digest = hash(&data);
        if digest != reference.sha256 {
            return Err(tom_media::Error::Replaced.into());
        }
        let view =
            std::str::from_utf8(&data).map_err(|_| Error::invalid("component manifest UTF-8"))?;
        let manifest: Manifest = serde_json::from_str(view)?;
        let mut names = BTreeSet::new();
        if !token(&manifest.id)
            || !token(&manifest.version)
            || manifest.width == 0
            || manifest.height == 0
            || u64::from(manifest.width) * u64::from(manifest.height) > 1920 * 1080
            || manifest.grid_us == 0
            || manifest.duration_us == 0
            || manifest.duration_us > 3_600_000_000
            || manifest.engine.trim().is_empty()
            || manifest.resources.len() > 12
            || manifest.resources.iter().any(|r| {
                !token(&r.name)
                    || !names.insert(&r.name)
                    || !matches!(r.mime.as_str(), "image/png" | "font/ttf")
            })
        {
            return Err(Error::invalid("component manifest conditions"));
        }
        let root = path
            .parent()
            .ok_or_else(|| Error::invalid("asset root"))?
            .to_owned();
        Ok(Self {
            manifest,
            digest,
            root,
        })
    }

    fn bytes(&self, asset: &Asset, limit: usize) -> Result<Vec<u8>> {
        let data = read_bounded(&super::session::read_path(&self.root, &asset.file)?, limit)?;
        if hash(&data) != asset.sha256 {
            return Err(tom_media::Error::Replaced.into());
        }
        Ok(data)
    }

    fn time_us(&self, time: Time) -> Result<u64> {
        let (n, d) = time.parts();
        let ticks = i128::from(n) * 1_000_000;
        if ticks < 0 || ticks % i128::from(d) != 0 {
            return Err(Error::invalid(
                "time is outside the component's exact microsecond grid",
            ));
        }
        let ticks =
            u64::try_from(ticks / i128::from(d)).map_err(|_| Error::invalid("component time"))?;
        if ticks >= self.manifest.duration_us || ticks % self.manifest.grid_us != 0 {
            return Err(Error::invalid(
                "time is outside the component's grid or half-open extent",
            ));
        }
        Ok(ticks)
    }

    pub fn frame_bytes(&self) -> usize {
        self.manifest.width as usize * self.manifest.height as usize * 4
    }

    pub fn validate_placement(&self, x: u32, y: u32, width: u32, height: u32) -> Result<()> {
        if u64::from(x) + u64::from(self.manifest.width) > u64::from(width)
            || u64::from(y) + u64::from(self.manifest.height) > u64::from(height)
        {
            return Err(Error::invalid(
                "component overlay lies outside render canvas",
            ));
        }
        Ok(())
    }

    pub fn frame_times(
        &self,
        layer: &Layer,
        frequency: u32,
        output_end: Time,
    ) -> Result<Vec<(u64, Time)>> {
        if layer.target.start() < Time::ZERO
            || layer.target.end() > output_end
            || layer.target.is_empty()
            || layer.offset < Time::ZERO
        {
            return Err(Error::invalid("component placement interval"));
        }
        let range = layer.target.absolute_samples(frequency)?;
        range
            .map(|index| {
                let on_grid = Time::new(
                    i64::try_from(index).map_err(|_| Error::invalid("frame index"))?,
                    i64::from(frequency),
                )?;
                let local = layer
                    .offset
                    .checked_add(on_grid.checked_sub(layer.target.start())?)?;
                self.time_us(local)?;
                Ok((index, local))
            })
            .collect()
    }

    pub fn frames(
        &self,
        extension: &Extension,
        instance: &Instance,
        times: &[Time],
        limit: usize,
        timeout: Duration,
        cancel: &Cancel,
    ) -> Result<Batch> {
        cancel.check()?;
        if !token(&instance.id)
            || !token(&instance.version)
            || !instance.parameters.is_object()
            || serde_json::to_vec(&instance.parameters)?.len() > 64 * 1024
        {
            return Err(Error::invalid("component instance or parameters"));
        }
        let count = times.len();
        let frame_bytes = self.frame_bytes();
        let bytes = count
            .checked_mul(frame_bytes)
            .filter(|n| *n <= limit)
            .ok_or_else(|| Error::invalid("RGBA batch budget"))?;
        if count == 0 || count > 600 {
            return Err(Error::invalid("RGBA batch count"));
        }
        let times = times
            .iter()
            .map(|t| self.time_us(*t))
            .collect::<Result<Vec<_>>>()?;
        let scratch = Scratch::new()?;
        fs::write(
            scratch.0.join("entry.js"),
            self.bytes(&self.manifest.entry, 256 * 1024)?,
        )?;
        let mut resources = Vec::new();
        for (index, asset) in self.manifest.resources.iter().enumerate() {
            cancel.check()?;
            let file = format!("resource-{index}");
            fs::write(
                scratch.0.join(&file),
                self.bytes(&asset.asset, 2 * 1024 * 1024)?,
            )?;
            resources.push(json!({"name":asset.name,"mime":asset.mime,"file":file,"sha256":asset.asset.sha256}));
        }
        let m = &self.manifest;
        let request = json!({"protocol":"1","format":"rgba8-srgb","width":m.width,"height":m.height,
            "entry":"entry.js","entry_sha256":m.entry.sha256,"engine":m.engine,"times_us":times,
            "parameters":instance.parameters,"resources":resources});
        let raw = extension.visual(request, &scratch.0, bytes + 64 * 1024 + 4, timeout, cancel)?;
        let prefix: [u8; 4] = raw
            .get(..4)
            .ok_or_else(|| Error::invalid("RGBA worker header"))?
            .try_into()
            .unwrap();
        let header_len = u32::from_le_bytes(prefix) as usize;
        if header_len > 64 * 1024 || raw.len() != 4 + header_len + bytes {
            return Err(Error::invalid("RGBA worker returned unexpected byte count"));
        }
        let mut receipt: Value = serde_json::from_slice(&raw[4..4 + header_len])?;
        if receipt["width"] != m.width
            || receipt["height"] != m.height
            || receipt["format"] != "rgba8-srgb"
            || receipt["engine"] != m.engine
            || receipt["times_us"] != json!(times)
            || receipt["entry_sha256"] != m.entry.sha256
            || receipt["resources"] != json!(resources)
        {
            return Err(Error::invalid("RGBA worker receipt contradicts input"));
        }
        let frames: Vec<Vec<u8>> = raw[4 + header_len..]
            .chunks_exact(frame_bytes)
            .map(<[u8]>::to_vec)
            .collect();
        receipt["rgba_sha256"] = json!(frames.iter().map(|f| hash(f)).collect::<Vec<_>>());
        receipt["instance"] = json!({"id":instance.id,"version":instance.version,
            "parameters_sha256":hash(&serde_json::to_vec(&instance.parameters)?)});
        receipt["component"] = json!({"id":m.id,"version":m.version,"sha256":self.digest});
        receipt["worker_sha256"] = json!(extension.digest());
        cancel.check()?;
        Ok(Batch {
            width: m.width,
            height: m.height,
            frames,
            receipt,
        })
    }
}

fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn read_bounded(path: &Path, limit: usize) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    File::open(path)?
        .take((limit + 1) as u64)
        .read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(Error::invalid("component resource byte budget"));
    }
    Ok(bytes)
}

struct Scratch(PathBuf);
impl Scratch {
    fn new() -> Result<Self> {
        let mut id = [0; 16];
        getrandom::fill(&mut id).map_err(|_| Error::invalid("visual scratch identity"))?;
        let path =
            std::env::temp_dir().join(format!("tom-visual-{:032x}", u128::from_be_bytes(id)));
        let mut builder = DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&path)?;
        Ok(Self(path))
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
