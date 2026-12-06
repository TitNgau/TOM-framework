use crate::{Result, emit};
use serde_json::json;
use tom_core::Time;
use tom_sdk::{
    continuous::{Format, Plan, RunId},
    device::{
        self, Buffering, ChannelMapping, Diagnostics, Direction, EndpointId, EndpointInfo, Request,
        UnderrunPolicy,
    },
};

pub fn exercise() -> Result<()> {
    let id = EndpointId {
        adapter: "rr-a.simulation".into(),
        uid: "synthetic-endpoint".into(),
    };
    let mono = Format::Audio {
        rate: 48_000,
        channels: 1,
    };
    let endpoint = EndpointInfo {
        id: id.clone(),
        adapter_version: "rr-a".into(),
        platform: "simulation".into(),
        name: "RR-A synthetic output".into(),
        direction: Direction::Output,
        format: Format::Audio {
            rate: 48_000,
            channels: 2,
        },
        available: true,
        native_handle: None,
        device_buffer: 256,
        buffer_range: Some((64, 1024)),
        rates: vec![(48_000, 48_000)],
        clock_domain: "simulation".into(),
        host_nanoseconds_per_tick: (1, 1),
        safety_offset: None,
        deadline_basis: "simulation".into(),
        device_latency: None,
        stream_latency: None,
    };
    let mut request = Request {
        endpoint: id,
        input: mono,
        expected_rate: 48_000,
        expected_period: 256,
        mapping: ChannelMapping::MonoToStereo,
        buffering: Buffering {
            capacity: 1024,
            prebuffer: 256,
            high: 512,
            low: 256,
            warm_callbacks: 0,
            drain_callbacks: 2,
            policy: UnderrunPolicy::SilenceKeepMediaOrder,
        },
        diagnostics: Diagnostics::default(),
        peak_limit: 0.014,
        source_condition: "synthetic".into(),
        computation_configuration: "none".into(),
        require_qualified: false,
    };
    let plan = Plan {
        id: RunId::fresh()?,
        origin: Time::ZERO,
        max_units: 256,
        depth: 1,
        byte_budget: 64 * 1024,
        expected_units: None,
        non_waiting: false,
        clip_unknown_tail: true,
        max_tail_units: 0,
        trace_limit: 0,
        trace_stride: 1,
        software_clock: None,
    };
    let mut rows = Vec::new();
    for (peak, allow) in [
        (0.01, true),
        (0.014, true),
        (0.014001, true),
        (0.25, true),
        (0.5, true),
        (1., true),
    ] {
        request.peak_limit = peak;
        let result = device::negotiate(&endpoint, &request, &plan, &[], false);
        assert_eq!(result.is_ok(), allow, "peak {peak}");
        rows.push(json!({"requested_peak":peak,"accepted":result.is_ok(),"error":result.err().map(|err|err.to_string())}));
    }
    emit(
        "CHECK",
        "device-peak-negotiation",
        6,
        vec![],
        6,
        json!({"hardware_opened":false,
        "require_qualified":false,"results":rows}),
    );
    Ok(())
}
