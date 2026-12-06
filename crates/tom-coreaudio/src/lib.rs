//! Optional Apple Silicon HAL output adapter.
#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

use serde_json::Value;
use std::{
    ffi::{CStr, CString, c_char, c_void},
    ptr::NonNull,
    sync::{Arc, Mutex},
};
use tom_media::{
    continuous::{Fault, Format, Result},
    device::*,
};

#[repr(C)]
#[derive(Default)]
struct RawEvent {
    begin: u64,
    submit: u64,
    end: u64,
    now_host: u64,
    output_host: u64,
    media_start: u64,
    queued: u64,
    sequence: u64,
    output_sample: f64,
    now_sample: f64,
    flags: u32,
    now_flags: u32,
    phase: u32,
    frames: u32,
    valid: u32,
}
#[repr(C)]
#[derive(Default)]
struct RawSnapshot {
    written: u64,
    consumed: u64,
    device_frames: u64,
    underrun: u64,
    padding: u64,
    warm: u64,
    drain: u64,
    peak: u64,
    callbacks: u64,
    late: u64,
    callback_overruns: u64,
    clock_faults: u64,
    diagnostic_lost: u64,
    done: u32,
    failed: u32,
}
unsafe extern "C" {
    fn tom_device_probe(uid: *const c_char, dst: *mut c_char, size: usize) -> i32;
    fn tom_hal_open(
        uid: *const c_char,
        rate: u32,
        period: u32,
        ring: u32,
        warm: u32,
        drain: u32,
        slots: u32,
        stride: u32,
        pcm: bool,
        cap: f32,
    ) -> *mut c_void;
    fn tom_hal_start(raw: *mut c_void) -> i32;
    fn tom_hal_stop(raw: *mut c_void) -> i32;
    fn tom_hal_bound(raw: *mut c_void) -> bool;
    fn tom_hal_eos(raw: *mut c_void);
    fn tom_hal_push(raw: *mut c_void, pcm: *const f32, count: u32, high: u32) -> i32;
    fn tom_hal_snapshot(raw: *mut c_void, pos: *mut RawSnapshot);
    fn tom_hal_take(raw: *mut c_void, event: *mut RawEvent, pcm: *mut f32, cap: usize) -> i32;
    fn tom_hal_host() -> u64;
    fn tom_hal_release(raw: *mut c_void);
}

pub struct CoreAudio;
impl CoreAudio {
    pub fn host_tick(&self) -> u64 {
        unsafe { tom_hal_host() }
    }
    /// Read-only native description, including observed diagnostics omitted from the portable type.
    pub fn inspect(&self) -> Result<Option<Value>> {
        let mut text = [0_i8; 8192];
        let status = unsafe {
            tom_device_probe(
                c"BuiltInSpeakerDevice".as_ptr(),
                text.as_mut_ptr(),
                text.len(),
            )
        };
        match status {
            0 => Ok(None),
            1 | 2 => serde_json::from_slice(unsafe { CStr::from_ptr(text.as_ptr()) }.to_bytes())
                .map(Some)
                .map_err(|e| Fault::Worker(e.to_string())),
            _ => Err(Fault::Worker("could not serialize HAL probe".into())),
        }
    }
}
fn rejected(s: &str) -> Fault {
    Fault::Invalid(s.into())
}
impl DeviceAdapter for CoreAudio {
    fn discover(&self) -> Result<Vec<EndpointInfo>> {
        let Some(v) = self.inspect()? else {
            return Ok(vec![]);
        };
        let u32_field = |key: &str| v[key].as_u64().and_then(|n| u32::try_from(n).ok());
        let rate = v["nominal_rate"]
            .as_f64()
            .filter(|n| n.fract() == 0.0)
            .ok_or_else(|| rejected("HAL rate"))? as u32;
        let id = EndpointId {
            adapter: "tom.coreaudio.hal".into(),
            uid: v["uid"].as_str().unwrap_or_default().into(),
        };
        Ok(vec![EndpointInfo {
            id,
            adapter_version: "1".into(),
            platform: format!(
                "macos-aarch64/{}/{}",
                v["os_build"]
                    .as_str()
                    .ok_or_else(|| rejected("HAL OS identity"))?,
                v["hardware_model"]
                    .as_str()
                    .ok_or_else(|| rejected("HAL hardware identity"))?
            ),
            name: v["name"].as_str().unwrap_or_default().into(),
            direction: Direction::Output,
            format: Format::Audio {
                rate,
                channels: u32_field("output_channels").unwrap_or(0) as u16,
            },
            available: v["compatible"].as_u64() == Some(1)
                && v["master_volume_scalar"]
                    .as_f64()
                    .is_some_and(|s| s > 0.0 && s <= 0.1),
            native_handle: v["id"].as_u64(),
            device_buffer: u32_field("buffer_frames").unwrap_or(0) as usize,
            buffer_range: v["buffer_range"]
                .as_array()
                .and_then(|r| Some((r.first()?.as_f64()? as usize, r.get(1)?.as_f64()? as usize))),
            rates: v["supported_rates"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|r| Some((r[0].as_f64()? as u32, r[1].as_f64()? as u32)))
                .collect(),
            clock_domain: format!(
                "{}:{}",
                v["uid"].as_str().unwrap_or_default(),
                u32_field("clock_domain").unwrap_or(0)
            ),
            host_nanoseconds_per_tick: (
                v["host_timebase"][0].as_u64().unwrap_or(0) as u32,
                v["host_timebase"][1].as_u64().unwrap_or(1) as u32,
            ),
            safety_offset: u32_field("safety_offset_frames"),
            deadline_basis: "hal-output-time-minus-reported-safety-offset".into(),
            device_latency: u32_field("device_latency_frames"),
            stream_latency: u32_field("stream_latency_frames"),
        }])
    }
    fn open(
        &self,
        grant: &OutputGrant,
        info: &EndpointInfo,
        r: &Request,
    ) -> Result<Arc<dyn OutputEndpoint>> {
        if !grant.authorizes_request(r)
            || info.id != r.endpoint
            || r.endpoint.adapter != "tom.coreaudio.hal"
            || r.endpoint.uid != "BuiltInSpeakerDevice"
        {
            return Err(rejected("unsupported HAL endpoint identity"));
        }
        let uid =
            CString::new(r.endpoint.uid.as_str()).map_err(|_| rejected("invalid device UID"))?;
        let narrow = |n: usize| u32::try_from(n).map_err(|_| Fault::Limit);
        let b = &r.buffering;
        let d = &r.diagnostics;
        let raw = unsafe {
            tom_hal_open(
                uid.as_ptr(),
                r.expected_rate,
                narrow(r.expected_period)?,
                narrow(b.capacity)?,
                narrow(b.warm_callbacks)?,
                narrow(b.drain_callbacks)?,
                narrow(d.slots)?,
                narrow(d.stride.max(1))?,
                d.pcm,
                r.peak_limit,
            )
        };
        let raw = NonNull::new(raw)
            .ok_or_else(|| rejected("HAL output configuration no longer available"))?;
        Ok(Arc::new(Hal {
            raw,
            life: Mutex::default(),
            producer: Mutex::default(),
            consumer: Mutex::default(),
        }))
    }
}
struct Hal {
    raw: NonNull<c_void>,
    life: Mutex<()>,
    producer: Mutex<()>,
    consumer: Mutex<()>,
}
// Core Audio exclusively owns the callback. Non-real-time lifecycle, producer and reader
// calls are separately serialized, and the native endpoint exchanges data via atomics.
unsafe impl Send for Hal {}
unsafe impl Sync for Hal {}
fn status(action: &str, value: i32) -> Result<()> {
    if value == 0 {
        Ok(())
    } else {
        Err(Fault::Worker(format!("Core Audio {action}: {value}")))
    }
}
impl OutputEndpoint for Hal {
    fn start(&self) -> Result<()> {
        let _one = self.life.lock().unwrap();
        status("start", unsafe { tom_hal_start(self.raw.as_ptr()) })
    }
    fn stop(&self) -> Result<()> {
        let _one = self.life.lock().unwrap();
        status("stop", unsafe { tom_hal_stop(self.raw.as_ptr()) })
    }
    fn verify_binding(&self) -> Result<()> {
        if unsafe { tom_hal_bound(self.raw.as_ptr()) } {
            Ok(())
        } else {
            Err(rejected(
                "device became unavailable or changed configuration",
            ))
        }
    }
    fn push(&self, data: &[f32], high: usize) -> Result<bool> {
        let _one = self.producer.lock().unwrap();
        let size = u32::try_from(data.len()).map_err(|_| Fault::Limit)?;
        let high = u32::try_from(high).map_err(|_| Fault::Limit)?;
        match unsafe { tom_hal_push(self.raw.as_ptr(), data.as_ptr(), size, high) } {
            1 => Ok(true),
            0 => Ok(false),
            -2 => Err(rejected("PCM outside device safety envelope")),
            n => Err(Fault::Worker(format!("HAL rejected PCM: {n}"))),
        }
    }
    fn finish_input(&self) {
        let _one = self.producer.lock().unwrap();
        unsafe { tom_hal_eos(self.raw.as_ptr()) };
    }
    fn position(&self) -> Position {
        let mut p = RawSnapshot::default();
        unsafe { tom_hal_snapshot(self.raw.as_ptr(), &mut p) };
        Position {
            written: p.written,
            submitted: p.consumed,
            device_frames: p.device_frames,
            underrun: p.underrun,
            padding: p.padding,
            warm: p.warm,
            drain: p.drain,
            peak: p.peak,
            callbacks: p.callbacks,
            late: p.late,
            callback_overruns: p.callback_overruns,
            clock_faults: p.clock_faults,
            diagnostic_lost: p.diagnostic_lost,
            drained: p.done != 0,
            failed: p.failed != 0,
        }
    }
    fn take_record(&self, pcm: &mut [f32]) -> Result<Option<Callback>> {
        let _one = self.consumer.lock().unwrap();
        let mut e = RawEvent::default();
        match unsafe { tom_hal_take(self.raw.as_ptr(), &mut e, pcm.as_mut_ptr(), pcm.len()) } {
            0 => Ok(None),
            1 => Ok(Some(Callback {
                begin: e.begin,
                submit: e.submit,
                end: e.end,
                now_host: e.now_host,
                output_host: e.output_host,
                media_start: e.media_start,
                queued: e.queued,
                sequence: e.sequence,
                output_sample: e.output_sample,
                now_sample: e.now_sample,
                flags: e.flags,
                now_flags: e.now_flags,
                phase: e.phase,
                frames: e.frames,
                valid: e.valid,
            })),
            _ => Err(Fault::Limit),
        }
    }
    fn host_tick(&self) -> u64 {
        unsafe { tom_hal_host() }
    }
}
impl Drop for Hal {
    fn drop(&mut self) {
        unsafe { tom_hal_release(self.raw.as_ptr()) }
    }
}
