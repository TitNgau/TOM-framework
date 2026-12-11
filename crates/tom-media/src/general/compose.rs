use super::{
    wire::{exact_span, exact_time},
    *,
};
use crate::Error;
use std::io::{Read, Seek, SeekFrom};
use tom_core::{Span, Time};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FrameRate {
    pub numerator: u32,
    pub denominator: u32,
}
impl FrameRate {
    pub fn time(self, frame: u32) -> Result<Time> {
        let n = i64::from(frame)
            .checked_mul(i64::from(self.denominator))
            .ok_or(Error::Limit)?;
        Ok(Time::new(n, i64::from(self.numerator))?)
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Canvas {
    pub width: u32,
    pub height: u32,
    pub rate: FrameRate,
    pub frames: u32,
    /// Straight alpha and sRGB code values.
    pub background: [u8; 4],
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Sampling {
    #[default]
    Nearest,
    Bilinear,
    Bicubic,
    Area,
}

impl Sampling {
    fn nearest(selection: &Self) -> bool {
        *selection == Self::Nearest
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LayerTransform {
    /// The destination is clipped at the canvas boundaries.
    pub target: Rect,
    /// A crop is specified in encoded source pixels before rotation.
    pub crop: Option<Rect>,
    /// Original whole-degree shorthand, or zero when an explicit angle is supplied.
    pub rotation: u16,
    #[serde(
        default,
        with = "super::wire::optional_time",
        skip_serializing_if = "Option::is_none"
    )]
    pub angle: Option<Time>,
    #[serde(default, skip_serializing_if = "Sampling::nearest")]
    pub sampling: Sampling,
    pub opacity: u8,
    /// Fade in and out within the use span. Zero gives a cut on that side.
    #[serde(default)]
    pub fade: u32,
}
impl LayerTransform {
    pub fn rotation_degrees(&self) -> Result<Time> {
        if self.angle.is_some() && self.rotation != 0 {
            return Err(Error::Invalid("use one rotation field".into()));
        }
        let value = self.angle.unwrap_or(Time::new(self.rotation.into(), 1)?);
        if value < Time::ZERO || value >= Time::new(360, 1)? {
            return Err(Error::Invalid(
                "rotation must be in [0, 360) degrees".into(),
            ));
        }
        Ok(value)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VisualTiming {
    #[serde(with = "exact_time")]
    pub source: Time,
    #[serde(with = "exact_span")]
    pub at: Span,
}

pub struct VisualInput {
    pub format: VisualSignal,
    pub data: Box<dyn ReadSeek>,
    pub timing: VisualTiming,
    pub transform: LayerTransform,
}

pub struct CompositionExecution<'a> {
    pub canvas: Canvas,
    pub memory_bytes: u64,
    pub cancel: &'a Cancel,
}

const MAX_LAYERS: usize = 128;
const MAX_FRAMES: u32 = 18_000;
const MAX_DIMENSION: u32 = 1920;

impl Canvas {
    pub fn signal(self) -> Result<VisualSignal> {
        if self.frames == 0
            || self.frames > MAX_FRAMES
            || self.rate.denominator == 0
            || self.rate.numerator == 0
            || u64::from(self.rate.numerator) > 120 * u64::from(self.rate.denominator)
            || self.width == 0
            || self.height == 0
            || self.width > MAX_DIMENSION
            || self.height > MAX_DIMENSION
        {
            return Err(Error::Limit);
        }
        Ok(VisualSignal {
            width: self.width,
            height: self.height,
            pixels: PixelFormat::Rgba8,
            rotation: 0,
            color: Color {
                primaries: Some("bt709".into()),
                transfer: Some("iec61966-2-1".into()),
                matrix: Some("gbr".into()),
                range: Some("pc".into()),
                alpha: Alpha::Straight,
                interpretation: Some(
                    "linear-light composition; encoded as straight-alpha sRGB".into(),
                ),
            },
            boundaries: (0..=self.frames)
                .map(|n| self.rate.time(n))
                .collect::<Result<_>>()?,
        })
    }
}

struct Layer {
    input: VisualInput,
    crop: Rect,
    rotation: u16,
    lut: [f32; 256],
}

impl Layer {
    fn new(input: VisualInput, end: Time, rate: FrameRate) -> Result<Self> {
        let format = &input.format;
        let color = &format.color;
        format.byte_len()?;
        if format.pixels != PixelFormat::Rgba8
            || !matches!(color.alpha, Alpha::Opaque | Alpha::Straight)
            || color.primaries.as_deref() != Some("bt709")
            || color.range.as_deref() != Some("pc")
            || color.matrix.as_deref() != Some("gbr")
        {
            return Err(Error::Unsupported(
                "composition needs supported straight SDR RGBA8",
            ));
        }
        let bt709 = match color.transfer.as_deref() {
            Some("bt709") => true,
            Some("iec61966-2-1") => false,
            _ => return Err(Error::Unsupported("composition transfer function")),
        };
        let (angle, denominator) = input.transform.rotation_degrees()?.parts();
        if denominator != 1
            || !matches!(angle, 0 | 90 | 180 | 270)
            || input.transform.sampling != Sampling::Nearest
        {
            return Err(Error::Unsupported(
                "reference compositor requires right-angle rotation and nearest sampling",
            ));
        }
        let crop = input.transform.crop.unwrap_or(Rect {
            x: 0,
            y: 0,
            width: format.width,
            height: format.height,
        });
        if crop.x < 0
            || crop.y < 0
            || crop.width == 0
            || crop.height == 0
            || u64::from(crop.x as u32) + u64::from(crop.width) > u64::from(format.width)
            || u64::from(crop.y as u32) + u64::from(crop.height) > u64::from(format.height)
            || input.transform.target.width == 0
            || input.transform.target.height == 0
        {
            return Err(Error::Unsupported("composition transform"));
        }
        let timing = input.timing;
        if timing.at.is_empty()
            || timing.at.start() < Time::ZERO
            || timing.at.end() > end
            || timing.source < Time::ZERO
            || (format.boundaries.is_empty() && timing.source != Time::ZERO)
            || (!format.boundaries.is_empty()
                && timing.source.checked_add(timing.at.length()?)?
                    > *format.boundaries.last().unwrap())
            || rate.time(input.transform.fade)? > timing.at.length()?
        {
            return Err(Error::Unsupported("composition time extent"));
        }
        let rotation = (format.rotation + angle as u16) % 360;
        let lut = std::array::from_fn(|i| decode_transfer(i as f32 / 255.0, bt709));
        Ok(Self {
            input,
            crop,
            rotation,
            lut,
        })
    }

    fn paint(&mut self, ctx: &mut Paint<'_>, time: Time) -> Result<()> {
        if time < self.input.timing.at.start() || time >= self.input.timing.at.end() {
            return Ok(());
        }
        let bounds = &self.input.format.boundaries;
        let elapsed = time.checked_sub(self.input.timing.at.start())?;
        let source = self.input.timing.source.checked_add(elapsed)?;
        let index = if bounds.is_empty() {
            0
        } else {
            bounds.partition_point(|v| *v <= source) - 1
        };
        let amount = self.input.format.frame_bytes()?;
        let frame = &mut ctx.raw[..amount as usize];
        self.input
            .data
            .seek(SeekFrom::Start(index as u64 * amount))?;
        self.input.data.read_exact(frame)?;

        let Rect {
            x,
            y,
            width,
            height,
        } = self.input.transform.target;
        let x1 = (i64::from(x) + i64::from(width)).min(i64::from(ctx.canvas.width));
        let y1 = (i64::from(y) + i64::from(height)).min(i64::from(ctx.canvas.height));
        let fade = self.input.transform.fade;
        let opacity = f32::from(self.input.transform.opacity) / 255.0
            * if fade == 0 {
                1.0
            } else {
                let limit = seconds(ctx.canvas.rate.time(fade)?);
                (seconds(elapsed) / limit)
                    .min(seconds(self.input.timing.at.end().checked_sub(time)?) / limit)
                    .min(1.0)
            };
        let sw = i64::from(self.crop.width);
        let sh = i64::from(self.crop.height);
        let (rw, rh) = if matches!(self.rotation, 90 | 270) {
            (sh, sw)
        } else {
            (sw, sh)
        };
        for dy in i64::from(y.max(0))..y1 {
            ctx.cancel.check()?;
            let ty = (dy - i64::from(y)) * rh / i64::from(height);
            for dx in i64::from(x.max(0))..x1 {
                let tx = (dx - i64::from(x)) * rw / i64::from(width);
                let (sx, sy) = match self.rotation {
                    0 => (tx, ty),
                    90 => (ty, sh - 1 - tx),
                    180 => (sw - 1 - tx, sh - 1 - ty),
                    _ => (sw - 1 - ty, tx),
                };
                let i = 4
                    * (((sy + i64::from(self.crop.y)) as usize) * self.input.format.width as usize
                        + (sx + i64::from(self.crop.x)) as usize);
                let b = &frame[i..i + 4];
                let alpha = opacity
                    * if self.input.format.color.alpha == Alpha::Opaque {
                        1.0
                    } else {
                        f32::from(b[3]) / 255.0
                    };
                let pixel = &mut ctx.linear[dy as usize * ctx.canvas.width as usize + dx as usize];
                for c in 0..3 {
                    pixel[c] = self.lut[b[c] as usize] * alpha + pixel[c] * (1.0 - alpha);
                }
                pixel[3] = alpha + pixel[3] * (1.0 - alpha);
            }
        }
        Ok(())
    }
}

struct Paint<'a> {
    canvas: Canvas,
    raw: &'a mut [u8],
    linear: &'a mut [[f32; 4]],
    cancel: &'a Cancel,
}

fn seconds(value: Time) -> f32 {
    let (n, d) = value.parts();
    n as f32 / d as f32
}

fn decode_transfer(x: f32, bt709: bool) -> f32 {
    if bt709 {
        if x < 0.081 {
            x / 4.5
        } else {
            ((x + 0.099) / 1.099).powf(1.0 / 0.45)
        }
    } else if x <= 0.04045 {
        x / 12.92
    } else {
        ((x + 0.055) / 1.055).powf(2.4)
    }
}
fn encode_srgb(x: f32) -> u8 {
    let x = if x <= 0.0031308 {
        x * 12.92
    } else {
        1.055 * x.powf(1.0 / 2.4) - 0.055
    };
    (x.clamp(0.0, 1.0) * 255.0).round_ties_even() as u8
}

impl CompositionExecution<'_> {
    pub fn run(
        &self,
        inputs: Vec<VisualInput>,
        sink: &mut dyn Write,
        mut progress: impl FnMut(u64),
    ) -> Result<VisualSignal> {
        let format = self.canvas.signal()?;
        if inputs.is_empty() || inputs.len() > MAX_LAYERS {
            return Err(Error::Limit);
        }
        let frame = format.frame_bytes()?;
        let largest = inputs
            .iter()
            .map(|v| v.format.frame_bytes())
            .collect::<tom_core::Result<Vec<_>>>()?
            .into_iter()
            .max()
            .unwrap_or(0);
        if frame * 5 + largest + (self.canvas.frames as u64 + 1) * 16 > self.memory_bytes {
            return Err(Error::Limit);
        }
        let end = *format.boundaries.last().unwrap();
        let mut layers = inputs
            .into_iter()
            .map(|input| Layer::new(input, end, self.canvas.rate))
            .collect::<Result<Vec<_>>>()?;
        let mut linear = vec![[0.0; 4]; frame as usize / 4];
        let mut output = vec![0; frame as usize];
        let mut raw = vec![0; usize::try_from(largest).map_err(|_| Error::Limit)?];
        let alpha = f32::from(self.canvas.background[3]) / 255.0;
        let mut base = self
            .canvas
            .background
            .map(|value| decode_transfer(f32::from(value) / 255.0, false) * alpha);
        base[3] = alpha;
        for (n, time) in format.boundaries[..self.canvas.frames as usize]
            .iter()
            .enumerate()
        {
            self.cancel.check()?;
            linear.fill(base);
            let mut ctx = Paint {
                canvas: self.canvas,
                raw: &mut raw,
                linear: &mut linear,
                cancel: self.cancel,
            };
            for input in &mut layers {
                input.paint(&mut ctx, *time)?;
            }
            let (pixels, _) = output.as_chunks_mut::<4>();
            for (data, pixel) in linear.iter().zip(pixels) {
                if data[3] > 0.0 {
                    for c in 0..3 {
                        pixel[c] = encode_srgb(data[c] / data[3]);
                    }
                } else {
                    pixel[..3].fill(0);
                }
                pixel[3] = (data[3].clamp(0.0, 1.0) * 255.0).round_ties_even() as u8;
            }
            sink.write_all(&output)?;
            progress(n as u64 + 1);
        }
        Ok(format)
    }
}
