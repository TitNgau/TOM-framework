//! Device control over the existing scoped SDK transport. PCM stays in the native data path.
use crate::{
    Access, CoreAudio, Error, Result, Session,
    continuous::{Plan, RunId, Source, WaveSource},
    device::{
        self, Anchor, DeviceAdapter, DeviceRun, EndpointId, EndpointInfo, Launch, OutputGrant,
        QualificationCatalog, Request,
    },
};
use serde_json::{Value, json};
use tom_core::{Revision, Time};
use tom_media::Cancel;

#[derive(Default)]
pub(crate) struct DeviceService {
    grant: Option<OutputGrant>,
    catalog: QualificationCatalog,
    run: Option<DeviceRun>,
    info: Option<EndpointInfo>,
    anchor: Option<Anchor>,
}
fn device_error(fault: crate::continuous::Fault) -> Error {
    Error::invalid(fault.to_string())
}
fn field<T: serde::de::DeserializeOwned>(req: &Value, key: &str) -> Result<T> {
    serde_json::from_value(req.get(key).ok_or_else(|| Error::invalid(key))?.clone())
        .map_err(Into::into)
}
fn endpoint(id: &EndpointId) -> Result<EndpointInfo> {
    CoreAudio
        .discover()
        .map_err(device_error)?
        .into_iter()
        .find(|d| &d.id == id)
        .ok_or_else(|| Error::invalid("selected physical endpoint unavailable"))
}
fn plan(req: &Value, r: &Request, frames: Option<u64>) -> Result<Plan> {
    let depth = req
        .get("runtime_depth")
        .map(|n| serde_json::from_value(n.clone()))
        .transpose()?
        .unwrap_or(2);
    let id = RunId::fresh().map_err(device_error)?;
    Ok(Plan {
        id,
        origin: Time::ZERO,
        max_units: r.expected_period,
        depth,
        byte_budget: 1 << 20,
        expected_units: frames,
        non_waiting: false,
        clip_unknown_tail: false,
        max_tail_units: 0,
        trace_limit: 256,
        trace_stride: 16,
        software_clock: None,
    })
}

impl Session {
    /// The server operator explicitly grants one locally selected output for full-access requests.
    pub fn enable_device_output(
        &mut self,
        id: EndpointId,
        catalog: QualificationCatalog,
    ) -> Result<()> {
        let grant = OutputGrant::for_selected_output(id.clone());
        self.configure_device_output(id, grant, catalog)
    }

    /// Enable a locally selected output with an explicit application-authorized peak.
    pub fn enable_device_output_with_peak(
        &mut self,
        id: EndpointId,
        peak: f32,
        catalog: QualificationCatalog,
    ) -> Result<()> {
        let grant =
            OutputGrant::for_selected_output_with_peak(id.clone(), peak).map_err(device_error)?;
        self.configure_device_output(id, grant, catalog)
    }

    fn configure_device_output(
        &mut self,
        id: EndpointId,
        grant: OutputGrant,
        catalog: QualificationCatalog,
    ) -> Result<()> {
        if self.device.run.is_some() {
            return Err(Error::invalid("device run already exists"));
        }
        if !endpoint(&id)?.available {
            return Err(Error::invalid("physical output unavailable"));
        }
        self.device.grant = Some(grant);
        self.device.catalog = catalog;
        Ok(())
    }

    pub(crate) fn device_call(
        &mut self,
        access: Access,
        op: &str,
        req: &Value,
        cancel: &Cancel,
    ) -> Result<Value> {
        cancel.check()?;
        match op {
            "device_discover" => Ok(json!(CoreAudio.discover().map_err(device_error)?)),
            "device_negotiate" => {
                let request: Request = field(req, "configuration")?;
                let info = endpoint(&request.endpoint)?;
                let profile = device::negotiate(
                    &info,
                    &request,
                    &plan(req, &request, req["frames"].as_u64())?,
                    &[],
                    false,
                )
                .map_err(device_error)?;
                Ok(
                    json!({"actual":info,"profile":profile,"qualification":self.device.catalog.matching(&profile)}),
                )
            }
            "device_start" => {
                access.require(Access::Full)?;
                let request: Request = field(req, "configuration")?;
                let grant = self
                    .device
                    .grant
                    .as_ref()
                    .filter(|g| g.authorizes(&request.endpoint))
                    .ok_or(Error::Denied)?;
                if self.device.run.is_some() {
                    return Err(Error::invalid("release the current device session first"));
                }
                if request.diagnostics.pcm {
                    return Err(Error::invalid(
                        "IPC controls the device without raw PCM capture",
                    ));
                }
                let (source, count): (Box<dyn Source>, u64) = if req.get("object").is_some() {
                    let revision: Revision = field::<String>(req, "expected")?.parse()?;
                    let source =
                        self.continuous_wave(access, revision, &field(req, "object")?, cancel)?;
                    let frames = source.remaining();
                    (Box::new(source), frames)
                } else {
                    let name: String = field(req, "file")?;
                    let wave =
                        WaveSource::open(&self.device_resource(&name)?).map_err(device_error)?;
                    let frames = wave.remaining();
                    (Box::new(wave), frames)
                };
                let plan = plan(req, &request, Some(count))?;
                let info = endpoint(&request.endpoint)?;
                let run = device::launch(
                    &CoreAudio,
                    grant,
                    &self.device.catalog,
                    Launch {
                        request,
                        plan,
                        source,
                        stages: vec![],
                        audit: None,
                    },
                )
                .map_err(device_error)?;
                let result = json!({"run":run.id(),"profile":run.profile(),"qualification":run.qualification()});
                self.device.info = Some(info);
                self.device.anchor = None;
                self.device.run = Some(run);
                Ok(result)
            }
            "device_status" | "device_stop" | "device_cancel" | "device_parameter"
            | "device_release" => {
                if op != "device_status" {
                    access.require(Access::Full)?;
                }
                let id = field(req, "run")?;
                let run = self
                    .device
                    .run
                    .as_ref()
                    .filter(|r| r.id() == id)
                    .ok_or_else(|| Error::invalid("stale device session"))?;
                match op {
                    "device_status" => {
                        for _ in 0..256 {
                            let Some(anchor) = run.take_record(&mut []).map_err(device_error)?
                            else {
                                break;
                            };
                            self.device.anchor = Some(anchor);
                        }
                        let info = self.device.info.as_ref().unwrap();
                        let estimate = self
                            .device
                            .anchor
                            .and_then(|a| a.estimated_sample(run.host_tick(), info));
                        Ok(
                            json!({"position":run.position(),"runtime":run.runtime_progress(),"finished":run.is_finished(),
                            "anchor":self.device.anchor,"HAL_estimated_sample":estimate,"qualification":run.qualification(),
                            "device_latency":info.device_latency,"stream_latency":info.stream_latency,"safety_offset":info.safety_offset}),
                        )
                    }
                    "device_stop" => {
                        run.stop();
                        Ok(json!({"stopping":true}))
                    }
                    "device_cancel" => {
                        run.cancel();
                        Ok(json!({"cancelling":true}))
                    }
                    "device_parameter" => {
                        run.parameter(id, field(req, "parameter")?)
                            .map_err(device_error)?;
                        Ok(json!({"scheduled":true}))
                    }
                    "device_release" => {
                        if !run.is_finished() {
                            return Err(Error::invalid("device session is still active"));
                        }
                        let run = self.device.run.take().unwrap();
                        Ok(json!(run.join().map_err(device_error)?))
                    }
                    _ => unreachable!(),
                }
            }
            _ => Err(Error::invalid("device operation")),
        }
    }
}
