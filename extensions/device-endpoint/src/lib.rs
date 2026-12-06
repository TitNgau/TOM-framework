//! Independent controlled endpoint for public-contract validation; never opens a real device.
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::Duration,
};
use tom_sdk::{
    continuous::{Fault, Format, Result},
    device::{
        Callback, DeviceAdapter, Direction, EndpointId, EndpointInfo, OutputEndpoint, OutputGrant,
        Position, Request,
    },
};

#[derive(Clone)]
pub struct Simulated {
    pub connected: Arc<AtomicBool>,
    pub matching_format: Arc<AtomicBool>,
}
impl Default for Simulated {
    fn default() -> Self {
        Self {
            connected: Arc::new(AtomicBool::new(true)),
            matching_format: Arc::new(AtomicBool::new(true)),
        }
    }
}
impl Simulated {
    pub fn id() -> EndpointId {
        EndpointId {
            adapter: "example.simulated".into(),
            uid: "virtual-contract-test".into(),
        }
    }
}
impl DeviceAdapter for Simulated {
    fn discover(&self) -> Result<Vec<EndpointInfo>> {
        Ok(vec![EndpointInfo {
            id: Self::id(),
            name: "Controlled test endpoint".into(),
            adapter_version: "1".into(),
            platform: "test-only".into(),
            direction: Direction::Output,
            format: Format::Audio {
                rate: 48000,
                channels: 2,
            },
            available: self.connected.load(Ordering::Relaxed),
            native_handle: None,
            device_buffer: 256,
            buffer_range: Some((256, 256)),
            rates: vec![(48000, 48000)],
            clock_domain: "test-only".into(),
            host_nanoseconds_per_tick: (1, 1),
            safety_offset: None,
            deadline_basis: "simulated fixture".into(),
            device_latency: None,
            stream_latency: None,
        }])
    }
    fn open(
        &self,
        grant: &OutputGrant,
        info: &EndpointInfo,
        request: &Request,
    ) -> Result<Arc<dyn OutputEndpoint>> {
        if !grant.authorizes(&request.endpoint)
            || info.id != Self::id()
            || request.endpoint != Self::id()
        {
            return Err(Fault::Invalid("endpoint identity".into()));
        }
        Ok(Arc::new(TestEndpoint {
            link: self.clone(),
            inner: Arc::new(Inner::default()),
            thread: Mutex::default(),
            received: None,
        }))
    }
}

#[derive(Default)]
struct Inner {
    state: Mutex<Position>,
    finish: AtomicBool,
    stop: AtomicBool,
}
struct TestEndpoint {
    link: Simulated,
    inner: Arc<Inner>,
    thread: Mutex<Option<JoinHandle<()>>>,
    received: Option<Arc<Mutex<Vec<u32>>>>,
}
impl OutputEndpoint for TestEndpoint {
    fn start(&self) -> Result<()> {
        self.verify_binding()?;
        let mut worker = self.thread.lock().unwrap();
        if worker.is_some() {
            return Err(Fault::Invalid("already started".into()));
        }
        let inner = self.inner.clone();
        *worker = Some(thread::spawn(move || {
            while !inner.stop.load(Ordering::Relaxed) {
                {
                    let mut p = inner.state.lock().unwrap();
                    let n = p.written.saturating_sub(p.submitted).min(256);
                    p.submitted += n;
                    p.device_frames += 256;
                    p.callbacks += 1;
                    if inner.finish.load(Ordering::Relaxed) && p.submitted == p.written {
                        p.drained = true;
                        break;
                    }
                }
                thread::sleep(Duration::from_millis(5));
            }
        }));
        Ok(())
    }
    fn stop(&self) -> Result<()> {
        self.inner.stop.store(true, Ordering::Relaxed);
        if let Some(worker) = self.thread.lock().unwrap().take() {
            worker
                .join()
                .map_err(|_| Fault::Worker("fixture stopped unexpectedly".into()))?;
        }
        Ok(())
    }
    fn verify_binding(&self) -> Result<()> {
        if self.link.connected.load(Ordering::Relaxed)
            && self.link.matching_format.load(Ordering::Relaxed)
        {
            Ok(())
        } else {
            Err(Fault::Worker(
                "injected adapter disconnect or format change".into(),
            ))
        }
    }
    fn push(&self, pcm: &[f32], high: usize) -> Result<bool> {
        let mut p = self.inner.state.lock().unwrap();
        let depth = p.written - p.submitted;
        if depth + pcm.len() as u64 > high as u64 {
            return Ok(false);
        }
        if let Some(raw) = &self.received {
            raw.lock()
                .unwrap()
                .extend(pcm.iter().map(|sample| sample.to_bits()));
        }
        p.written += pcm.len() as u64;
        p.peak = p.peak.max(p.written - p.submitted);
        Ok(true)
    }
    fn finish_input(&self) {
        self.inner.finish.store(true, Ordering::Relaxed);
    }
    fn position(&self) -> Position {
        *self.inner.state.lock().unwrap()
    }
    fn take_record(&self, _: &mut [f32]) -> Result<Option<Callback>> {
        Ok(None)
    }
    fn host_tick(&self) -> u64 {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tom_core::Time;
    use tom_sdk::{
        continuous::{Control, Input, Payload, Plan, RunId, Source},
        device::*,
    };

    struct Tone {
        remaining: Option<u64>,
        amplitude: f32,
    }
    impl Source for Tone {
        fn format(&self) -> Format {
            Format::Audio {
                rate: 48000,
                channels: 1,
            }
        }
        fn read(&mut self, p: &mut Payload, _: &Control) -> Result<Option<Input>> {
            if self.remaining == Some(0) {
                return Ok(None);
            }
            let count = self.remaining.unwrap_or(256).min(256);
            if let Some(n) = &mut self.remaining {
                *n -= count;
            }
            for (index, sample) in p.audio()?[..count as usize].iter_mut().enumerate() {
                *sample = if index % 2 == 0 {
                    self.amplitude
                } else {
                    -self.amplitude
                };
            }
            Ok(Some(Input {
                units: count as usize,
                interval: None,
            }))
        }
    }
    fn launch_request(frames: Option<u64>) -> Launch {
        let source = Tone {
            remaining: frames,
            amplitude: 0.001,
        };
        let request = Request {
            endpoint: Simulated::id(),
            input: source.format(),
            expected_rate: 48000,
            expected_period: 256,
            mapping: ChannelMapping::MonoToStereo,
            buffering: Buffering {
                capacity: 1024,
                prebuffer: 512,
                high: 1024,
                low: 768,
                warm_callbacks: 0,
                drain_callbacks: 1,
                policy: UnderrunPolicy::SilenceKeepMediaOrder,
            },
            diagnostics: Diagnostics::default(),
            peak_limit: 0.01,
            source_condition: "fixture".into(),
            computation_configuration: "none".into(),
            require_qualified: false,
        };
        let plan = Plan {
            id: RunId::fresh().unwrap(),
            origin: Time::ZERO,
            max_units: 256,
            depth: 2,
            byte_budget: 16384,
            expected_units: frames,
            non_waiting: false,
            clip_unknown_tail: false,
            max_tail_units: 0,
            trace_limit: 0,
            trace_stride: 1,
            software_clock: None,
        };
        Launch {
            request,
            plan,
            source: Box::new(source),
            stages: vec![],
            audit: None,
        }
    }

    struct PeakProbe {
        maximum: f32,
        received: Arc<Mutex<Vec<u32>>>,
    }

    impl DeviceAdapter for PeakProbe {
        fn discover(&self) -> Result<Vec<EndpointInfo>> {
            Simulated::default().discover()
        }
        fn peak_ceiling(&self, _: &EndpointInfo) -> Result<f32> {
            Ok(self.maximum)
        }
        fn open(
            &self,
            grant: &OutputGrant,
            info: &EndpointInfo,
            request: &Request,
        ) -> Result<Arc<dyn OutputEndpoint>> {
            if !grant.authorizes_request(request) || info.id != Simulated::id() {
                return Err(Fault::Invalid("unauthorized test endpoint".into()));
            }
            Ok(Arc::new(TestEndpoint {
                link: Simulated::default(),
                inner: Arc::new(Inner::default()),
                thread: Mutex::default(),
                received: Some(self.received.clone()),
            }))
        }
    }

    fn at_peak(requested: f32, sample: f32) -> Launch {
        let mut launch = launch_request(Some(513));
        launch.request.peak_limit = requested;
        launch.source = Box::new(Tone {
            remaining: Some(513),
            amplitude: sample,
        });
        launch
    }

    #[test]
    fn normalized_pcm_is_unchanged_and_output_policies_are_independent() {
        let mut adapter = PeakProbe {
            maximum: 1.0,
            received: Arc::default(),
        };
        let id = Simulated::id();
        let info = adapter.discover().unwrap().remove(0);
        let grant = OutputGrant::for_selected_output_with_peak(id.clone(), 1.0).unwrap();
        let low = OutputGrant::for_selected_output(id.clone());
        let catalog = QualificationCatalog::default();
        for peak in [0.01f32, 0.014, 0.014001, 0.25, 0.5, 1.0] {
            let request = at_peak(peak, peak);
            let profile = negotiate(&info, &request.request, &request.plan, &[], false).unwrap();
            assert_eq!(profile.peak_limit_bits, peak.to_bits());
            let report = launch(&adapter, &grant, &catalog, request)
                .unwrap()
                .join()
                .unwrap();
            assert!(report.released && report.qualification.is_none());
            assert_eq!(report.position.submitted, 513);
            let mut raw = adapter.received.lock().unwrap();
            assert_eq!(raw.len(), 513);
            assert!(raw.iter().enumerate().all(|(i, &sample)| sample ==
                (if i % 2 == 0 { peak } else { -peak }).to_bits()));
            eprintln!("peak {peak}: 513 normalized F32 samples bit-exact at endpoint");
            raw.clear();
        }
        for bad in [0.0, -0.5, 1.001, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert!(OutputGrant::for_selected_output_with_peak(id.clone(), bad).is_err());
            assert!(launch(&adapter, &grant, &catalog, at_peak(bad, 0.0)).is_err());
        }
        assert!(launch(&adapter, &low, &catalog, at_peak(0.014001, 0.0)).is_err());
        let wrong = OutputGrant::for_selected_output_with_peak(
            EndpointId {
                adapter: id.adapter.clone(),
                uid: "other".into(),
            },
            1.0,
        )
        .unwrap();
        assert!(launch(&adapter, &wrong, &catalog, at_peak(0.25, 0.0)).is_err());
        adapter.maximum = 0.5;
        assert!(launch(&adapter, &grant, &catalog, at_peak(1.0, 0.0)).is_err());
        let trial = at_peak(0.014, 0.014);
        let low_catalog = QualificationCatalog(vec![Qualification {
            profile: negotiate(&info, &trial.request, &trial.plan, &[], false).unwrap(),
            minimum_round_seconds: 1,
            verified_rounds: 1,
            evidence: "simulated low-level match".into(),
        }]);
        let mut high = at_peak(0.25, 0.25);
        high.request.require_qualified = true;
        assert!(launch(&adapter, &grant, &low_catalog, high).is_err());
        for bad in [0.26, f32::NAN, f32::INFINITY] {
            let report = launch(&adapter, &grant, &catalog, at_peak(0.25, bad))
                .unwrap()
                .join()
                .unwrap();
            assert!(matches!(
                report.runtime.end,
                tom_sdk::continuous::End::Failed(_)
            ));
            assert!(report.released && report.position.submitted == 0);
            assert!(adapter.received.lock().unwrap().is_empty());
        }
        eprintln!(
            "invalid request, endpoint policy, output grant, qualification mismatch and invalid data rejected"
        );
    }

    #[test]
    fn independent_device_sink_formats_profiles_grants_and_partial_tail() {
        let adapter = Simulated::default();
        let mut r = launch_request(Some(1409));
        let info = adapter.discover().unwrap().remove(0);
        let profile = negotiate(&info, &r.request, &r.plan, &[], false).unwrap();
        assert_eq!(profile.deadline, "simulated fixture");
        let grant = OutputGrant::for_selected_output(info.id.clone());
        let wrong = OutputGrant::for_selected_output(EndpointId {
            adapter: info.id.adapter.clone(),
            uid: "wrong".into(),
        });
        assert!(
            launch(
                &adapter,
                &wrong,
                &QualificationCatalog::default(),
                launch_request(Some(1409))
            )
            .is_err()
        );
        r.request.require_qualified = true;
        assert!(launch(&adapter, &grant, &QualificationCatalog::default(), r).is_err());
        let record = QualificationCatalog(vec![Qualification {
            profile,
            minimum_round_seconds: 1,
            verified_rounds: 1,
            evidence: "simulated profile matcher fixture (no device qualification)".into(),
        }]);
        let mut request = launch_request(Some(1409));
        request.request.require_qualified = true;
        let run = launch(&adapter, &grant, &record, request).unwrap();
        assert_eq!(run.join().unwrap().position.submitted, 1409);
        let mut mismatch = launch_request(Some(1409));
        mismatch.request.expected_rate = 44100;
        assert!(launch(&adapter, &grant, &record, mismatch).is_err());
        let mut change = launch_request(Some(1409));
        change.request.require_qualified = true;
        change.request.buffering.capacity = 2048;
        assert!(launch(&adapter, &grant, &record, change).is_err());
    }

    #[test]
    fn loss_and_format_change_are_independent_injected_faults() {
        for format in [false, true] {
            let adapter = Simulated::default();
            let grant = OutputGrant::for_selected_output(Simulated::id());
            let run = launch(
                &adapter,
                &grant,
                &QualificationCatalog::default(),
                launch_request(None),
            )
            .unwrap();
            let limit = std::time::Instant::now() + Duration::from_secs(2);
            while run.position().submitted == 0 {
                assert!(std::time::Instant::now() < limit);
                thread::sleep(Duration::from_millis(2));
            }
            if format {
                adapter.matching_format.store(false, Ordering::Relaxed);
            } else {
                adapter.connected.store(false, Ordering::Relaxed);
            }
            let report = run.join().unwrap();
            assert!(report.released && report.device_error.is_some());
            assert!(report.position.submitted > 0);
        }
    }
}
