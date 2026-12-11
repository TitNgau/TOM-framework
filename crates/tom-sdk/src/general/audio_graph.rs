//! Execute checked native wires with bounded blocks and private seekable intermediates.
use super::{
    AudioFormat, AudioInput, AudioOperation, AudioOutput, AudioSelection, AudioSignal, Budget,
    Clipping, Rounding,
};
use crate::{Cancel, Error, Result};
use serde::Serialize;
use std::{
    collections::BTreeMap,
    fs::{File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    ops::Range,
    path::Path,
    sync::{Arc, Mutex},
};
use tom_core::computation::{Compiled, ComputationRef, PlanInput, Port};
use tom_media::general::AudioExecution;

#[derive(Serialize)]
pub(crate) struct AudioGraph {
    pub usage: ComputationRef,
    pub configuration: ComputationRef,
    pub definition: ComputationRef,
    pub output_name: String,
    pub inputs: BTreeMap<String, AudioSelection>,
    nodes: Vec<GraphNode>,
    output_node: usize,
    pub budget: Budget,
    pub rounding: Rounding,
    pub clipping: Clipping,
}

#[derive(Serialize)]
struct GraphNode {
    key: ComputationRef,
    inputs: Vec<PlanInput>,
    output: AudioFormat,
    operation: AudioOperation,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Extent {
    pub frames: u64,
    pub latency: u64,
    pub tail: u64,
}

pub(crate) struct GraphReceipt {
    pub signal: AudioSignal,
    pub extent: Extent,
    pub scratch_bytes: u64,
    pub nodes: u32,
}

fn from_wire<'a, T>(
    wire: &PlanInput,
    inputs: &'a BTreeMap<String, T>,
    nodes: &'a [T],
) -> Result<&'a T> {
    match wire {
        PlanInput::External(name) => inputs.get(name),
        PlanInput::Output { step, port } if port == "out" => nodes.get(*step),
        _ => None,
    }
    .ok_or(Error::ContractMismatch)
}

impl AudioGraph {
    pub(crate) fn new(
        compiled: &Compiled,
        usage: ComputationRef,
        output_name: &str,
        inputs: BTreeMap<String, AudioSelection>,
        rounding: Rounding,
        clipping: Clipping,
        budget: Budget,
    ) -> Result<Self> {
        budget.check()?;
        if !compiled.resources.is_empty()
            || compiled.steps.is_empty()
            || !inputs.keys().eq(compiled.inputs.keys())
            || compiled
                .inputs
                .values()
                .any(|port| !matches!(port, Port::NativeAudio { .. }))
            || !matches!(
                compiled.output_ports.get(output_name),
                Some(Port::NativeAudio { .. })
            )
        {
            return Err(Error::ContractMismatch);
        }
        let Some(PlanInput::Output {
            step: output_node,
            port,
        }) = compiled.outputs.get(output_name)
        else {
            return Err(Error::invalid(
                "native graph output must be produced by a node",
            ));
        };
        if port != "out" {
            return Err(Error::ContractMismatch);
        }
        let nodes = compiled
            .steps
            .iter()
            .map(|step| {
                if step.bytes > budget.working_bytes {
                    return Err(tom_media::Error::Limit.into());
                }
                let (operation, output) = super::computation::native_builtin(step)?;
                Ok(GraphNode {
                    key: step.key,
                    inputs: step.inputs.values().cloned().collect(),
                    output,
                    operation,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(Self {
            usage,
            configuration: compiled.configuration,
            definition: compiled.definition,
            output_name: output_name.into(),
            inputs,
            nodes,
            output_node: *output_node,
            budget,
            rounding,
            clipping,
        })
    }

    pub(crate) fn run(
        &self,
        directory: &Path,
        pinned: BTreeMap<String, (File, AudioSignal, Range<u64>)>,
        output: &mut dyn Write,
        cancel: &Cancel,
        mut progress: impl FnMut(u64),
    ) -> Result<GraphReceipt> {
        let files = pinned
            .into_iter()
            .map(|(name, (file, signal, range))| {
                (
                    name,
                    Source {
                        file: Arc::new(Mutex::new(file)),
                        signal,
                        range,
                    },
                )
            })
            .collect::<BTreeMap<_, _>>();
        let incoming = files
            .iter()
            .map(|(name, asset)| {
                (
                    name.clone(),
                    Extent {
                        frames: asset.range.end - asset.range.start,
                        latency: 0,
                        tail: 0,
                    },
                )
            })
            .collect::<BTreeMap<_, _>>();
        let mut extents = Vec::new();
        let mut scratch_bytes = 0u64;
        for node in &self.nodes {
            cancel.check()?;
            let mut sources = node
                .inputs
                .iter()
                .map(|wire| from_wire(wire, &incoming, &extents));
            let base = *sources.next().ok_or(Error::ContractMismatch)??;
            for extent in sources {
                if *extent? != base {
                    return Err(Error::invalid(
                        "native graph fan-in has unequal extent, latency or tail",
                    ));
                }
            }
            let offset = node.operation.layout(node.inputs.len())?;
            let extent = Extent {
                frames: base
                    .frames
                    .checked_add(u64::from(offset.tail))
                    .ok_or(tom_media::Error::Limit)?,
                latency: base
                    .latency
                    .checked_add(u64::from(offset.latency))
                    .ok_or(tom_media::Error::Limit)?,
                tail: base
                    .tail
                    .checked_add(u64::from(offset.tail))
                    .ok_or(tom_media::Error::Limit)?,
            };
            let signal = AudioSignal {
                format: node.output,
                frames: extent.frames,
            };
            scratch_bytes = scratch_bytes
                .checked_add(signal.byte_len()?)
                .ok_or(tom_media::Error::Limit)?;
            extents.push(extent);
        }
        let extent = extents[self.output_node];
        let selected = AudioSignal {
            format: self.nodes[self.output_node].output,
            frames: extent.frames,
        };
        // The selected node's staged bytes coexist with the publication copy.
        scratch_bytes = scratch_bytes
            .checked_add(selected.byte_len()?)
            .ok_or(tom_media::Error::Limit)?;
        if scratch_bytes > self.budget.temporary_bytes {
            return Err(tom_media::Error::Limit.into());
        }
        let mut intermediates = Vec::new();
        let mut completed = 0u64;
        for (i, node) in self.nodes.iter().enumerate() {
            cancel.check()?;
            let inputs = node
                .inputs
                .iter()
                .map(|wire| from_wire(wire, &files, &intermediates).map(Source::audio_input))
                .collect::<Result<_>>()?;
            let path = directory.join(format!("graph-{i}"));
            let file = OpenOptions::new()
                .read(true)
                .write(true)
                .create_new(true)
                .open(path)?;
            let predicted = AudioSignal {
                format: node.output,
                frames: extents[i].frames,
            };
            let mut limited = Capped {
                file,
                remaining: predicted.byte_len()?,
            };
            let actual = AudioExecution {
                operation: node.operation,
                output: AudioOutput {
                    sample: node.output.sample,
                    rounding: self.rounding,
                    clipping: self.clipping,
                },
                block_frames: self.budget.block_frames as usize,
                memory_bytes: self.budget.working_bytes,
                cancel,
            }
            .run(inputs, &mut limited, |frames| progress(completed + frames))?;
            if predicted != actual || limited.remaining != 0 {
                return Err(Error::ContractMismatch);
            }
            completed += actual.frames;
            intermediates.push(Source {
                file: Arc::new(Mutex::new(limited.file)),
                signal: actual,
                range: 0..actual.frames,
            });
        }
        let mut source = intermediates[self.output_node].reader();
        let mut buffer = [0u8; 64 * 1024];
        loop {
            cancel.check()?;
            let count = source.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            output.write_all(&buffer[..count])?;
        }
        Ok(GraphReceipt {
            signal: selected,
            extent,
            scratch_bytes,
            nodes: self.nodes.len() as u32,
        })
    }
}

struct Capped {
    file: File,
    remaining: u64,
}

impl Write for Capped {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if bytes.len() as u64 > self.remaining {
            return Err(std::io::ErrorKind::FileTooLarge.into());
        }
        let count = self.file.write(bytes)?;
        self.remaining -= count as u64;
        Ok(count)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.file.flush()
    }
}

struct Source {
    file: Arc<Mutex<File>>,
    signal: AudioSignal,
    range: Range<u64>,
}

impl Source {
    fn reader(&self) -> Cursor {
        Cursor {
            file: self.file.clone(),
            at: 0,
            bytes: self.signal.byte_len().expect("validated graph signal"),
        }
    }
    fn audio_input(&self) -> AudioInput {
        AudioInput {
            signal: self.signal,
            range: self.range.clone(),
            data: Box::new(self.reader()),
        }
    }
}

// Duplicating a file descriptor would share its OS seek offset. Fan-out and
// two inputs to the same node instead get distinct logical offsets.
struct Cursor {
    file: Arc<Mutex<File>>,
    at: u64,
    bytes: u64,
}
impl Read for Cursor {
    fn read(&mut self, data: &mut [u8]) -> std::io::Result<usize> {
        let mut file = self.file.lock().map_err(|_| std::io::ErrorKind::Other)?;
        file.seek(SeekFrom::Start(self.at))?;
        let count = file.read(data)?;
        self.at += count as u64;
        Ok(count)
    }
}
impl Seek for Cursor {
    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        let next = match pos {
            SeekFrom::Start(n) => Some(n),
            SeekFrom::End(n) => self.bytes.checked_add_signed(n),
            SeekFrom::Current(n) => self.at.checked_add_signed(n),
        }
        .ok_or(std::io::ErrorKind::InvalidInput)?;
        self.at = next;
        Ok(next)
    }
}
