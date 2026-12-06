use super::*;
use std::{
    collections::VecDeque,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        Condvar, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
    },
    thread::{self, JoinHandle},
    time::Instant,
};

const POLL: Duration = Duration::from_millis(2);
const MAX_PARAMS: usize = 128;

#[derive(Default)]
struct State {
    stop: bool,
    done: bool,
    fault: Option<Fault>,
}
#[derive(Default)]
struct Parameters {
    floor: u64,
    closed: bool,
    pending: Vec<Parameter>,
    applied_count: u64,
    recent: VecDeque<Parameter>,
}
#[derive(Default)]
struct Counters {
    produced: AtomicU64,
    accepted: AtomicU64,
    processed: AtomicU64,
    delivered: AtomicU64,
    rejected: AtomicU64,
    tail: AtomicU64,
}
struct Shared {
    id: RunId,
    stages: usize,
    started: Instant,
    clock_epoch: OnceLock<Instant>,
    running: AtomicBool,
    cancelled: AtomicBool,
    state: Mutex<State>,
    parameters: Mutex<Parameters>,
    counts: Counters,
    rejected_range: Mutex<Option<(u64, u64)>>,
}

#[derive(Clone)]
pub struct Control(Arc<Shared>, Option<Arc<AtomicBool>>);
impl Control {
    pub fn id(&self) -> RunId {
        self.0.id
    }
    pub fn is_running(&self) -> bool {
        self.0.running.load(Relaxed)
    }
    pub fn check(&self) -> Result<()> {
        if self.0.cancelled.load(Relaxed) || self.1.as_ref().is_some_and(|flag| flag.load(Relaxed))
        {
            Err(Fault::Cancelled)
        } else {
            Ok(())
        }
    }
    pub fn stop(&self) {
        let mut state = self.0.state.lock().unwrap();
        if !state.done {
            state.stop = true;
        }
    }
    pub fn stopping(&self) -> bool {
        self.0.state.lock().unwrap().stop
    }
    pub fn cancel(&self) {
        self.fail(Fault::Cancelled);
    }
    fn fail(&self, fault: Fault) {
        let mut state = self.0.state.lock().unwrap();
        if !state.done && state.fault.is_none() {
            state.fault = Some(fault);
            self.0.cancelled.store(true, Relaxed);
        }
    }
    pub fn progress(&self) -> Progress {
        let c = &self.0.counts;
        Progress {
            produced: c.produced.load(Relaxed),
            accepted: c.accepted.load(Relaxed),
            processed: c.processed.load(Relaxed),
            delivered: c.delivered.load(Relaxed),
            rejected: c.rejected.load(Relaxed),
            tail: c.tail.load(Relaxed),
        }
    }
    pub fn schedule(&self, id: RunId, parameter: Parameter) -> Result<()> {
        self.check()?;
        if id != self.id() || parameter.stage >= self.0.stages || !parameter.value.is_finite() {
            return Err(invalid("parameter request or stale generation"));
        }
        let mut params = self.0.parameters.lock().unwrap();
        if params.closed || parameter.unit < params.floor {
            return Err(invalid("parameter boundary already closed"));
        }
        if params.pending.len() == MAX_PARAMS {
            return Err(Fault::Limit);
        }
        let key = |p: &Parameter| (p.unit, p.stage, p.id);
        let position = params
            .pending
            .binary_search_by_key(&key(&parameter), key)
            .err()
            .ok_or_else(|| invalid("duplicate scheduled parameter"))?;
        params.pending.insert(position, parameter);
        Ok(())
    }

    fn apply(&self, block: Block, stages: &mut [Box<dyn Computation>]) -> Result<()> {
        let mut ready = [None; MAX_PARAMS];
        {
            let mut params = self.0.parameters.lock().unwrap();
            params.floor = block.start + block.units as u64;
            if params.pending.first().is_some_and(|p| p.unit < block.start) {
                return Err(invalid("missed parameter boundary"));
            }
            let count = params.pending.partition_point(|p| p.unit == block.start);
            if params
                .pending
                .get(count)
                .is_some_and(|p| p.unit < params.floor)
            {
                return Err(invalid("parameter falls inside media block"));
            }
            for (entry, parameter) in ready.iter_mut().zip(params.pending.drain(..count)) {
                *entry = Some(parameter);
            }
        }
        for p in ready.into_iter().flatten() {
            stages[p.stage].parameter(p.id, p.value, self)?;
            let mut params = self.0.parameters.lock().unwrap();
            params.applied_count += 1;
            if params.recent.len() == MAX_PARAMS {
                params.recent.pop_front();
            }
            params.recent.push_back(p);
        }
        Ok(())
    }

    pub fn wait(&self, time: Duration) -> Result<()> {
        self.wait_until(Instant::now().checked_add(time).ok_or(Fault::Limit)?)
    }
    fn wait_until(&self, until: Instant) -> Result<()> {
        while let Some(left) = until.checked_duration_since(Instant::now()) {
            self.check()?;
            thread::sleep(left.min(POLL));
        }
        self.check()
    }
    fn stamp(&self) -> u64 {
        self.0.started.elapsed().as_nanos().min(u64::MAX.into()) as u64
    }
}

struct QueueState<T> {
    data: VecDeque<T>,
    closed: bool,
    peak: usize,
    full: u64,
}
struct Queue<T> {
    limit: usize,
    state: Mutex<QueueState<T>>,
    wake: Condvar,
}
impl<T> Queue<T> {
    fn new(limit: usize) -> Self {
        Self {
            limit,
            state: Mutex::new(QueueState {
                data: VecDeque::with_capacity(limit),
                closed: false,
                peak: 0,
                full: 0,
            }),
            wake: Condvar::new(),
        }
    }
    fn push(
        &self,
        value: T,
        control: &Control,
        no_wait: bool,
        accepted: impl FnOnce(&mut T),
    ) -> Result<()> {
        let mut state = self.state.lock().unwrap();
        if state.data.len() == self.limit {
            state.full += 1;
        }
        while state.data.len() == self.limit && !state.closed {
            control.check()?;
            if no_wait {
                return Err(Fault::Overload);
            }
            state = self.wake.wait_timeout(state, POLL).unwrap().0;
        }
        control.check()?;
        if state.closed {
            return Err(invalid("closed media edge"));
        }
        let mut value = value;
        accepted(&mut value);
        state.data.push_back(value);
        state.peak = state.peak.max(state.data.len());
        self.wake.notify_one();
        Ok(())
    }
    fn pop(&self, control: &Control) -> Result<Option<T>> {
        let mut state = self.state.lock().unwrap();
        loop {
            control.check()?;
            if let Some(value) = state.data.pop_front() {
                self.wake.notify_one();
                return Ok(Some(value));
            }
            if state.closed {
                return Ok(None);
            }
            state = self.wake.wait_timeout(state, POLL).unwrap().0;
        }
    }
    fn close(&self) {
        self.state.lock().unwrap().closed = true;
        self.wake.notify_all();
    }
    fn stats(&self) -> (usize, u64) {
        let state = self.state.lock().unwrap();
        (state.peak, state.full)
    }
}

struct Slot {
    pool: Arc<Mutex<Vec<Payload>>>,
    data: Option<Payload>,
}
impl Slot {
    fn take(pool: &Arc<Mutex<Vec<Payload>>>) -> Result<Self> {
        let data = pool.lock().unwrap().pop().ok_or(Fault::Limit)?;
        Ok(Self {
            data: Some(data),
            pool: pool.clone(),
        })
    }
    fn get(&self) -> &Payload {
        self.data.as_ref().unwrap()
    }
    fn get_mut(&mut self) -> &mut Payload {
        self.data.as_mut().unwrap()
    }
}
impl Drop for Slot {
    fn drop(&mut self) {
        self.pool.lock().unwrap().push(self.data.take().unwrap());
    }
}
struct Packet {
    slot: Slot,
    marks: Mark,
}

/// Loss-tolerant monitor, with permanent detach on first missed block.
pub struct Monitor {
    depth: usize,
    sink: Box<dyn Sink>,
}
impl Monitor {
    pub fn new(depth: usize, sink: impl Sink + 'static) -> Self {
        Self {
            depth,
            sink: Box::new(sink),
        }
    }
}
struct Tap {
    queue: Queue<Packet>,
    detached: Arc<AtomicBool>,
    delivered: AtomicU64,
    missing: Mutex<Option<u64>>,
    pool: Arc<Mutex<Vec<Payload>>>,
}
impl Tap {
    fn miss(&self, unit: u64) {
        let mut missing = self.missing.lock().unwrap();
        *missing = Some(missing.map_or(unit, |first| first.min(unit)));
        self.detached.store(true, Relaxed);
        self.queue.close();
    }
    fn deliver(&self, packet: &Packet, control: &Control) {
        if self.detached.load(Relaxed) {
            return;
        }
        let make_copy = || -> Result<()> {
            let mut slot = Slot::take(&self.pool)?;
            match (slot.get_mut(), packet.slot.get()) {
                (Payload::Audio(dst), Payload::Audio(src)) => dst.copy_from_slice(src),
                (Payload::Visual(dst), Payload::Visual(src)) => dst.copy_from_slice(src),
                _ => return Err(invalid("monitor format")),
            }
            self.queue.push(
                Packet {
                    slot,
                    marks: packet.marks.clone(),
                },
                control,
                true,
                |_| {},
            )
        };
        if make_copy().is_err() {
            self.miss(packet.marks.block.start);
        }
    }
}

struct MediaPath {
    format: Format,
    bytes: usize,
    budget: usize,
    plan: Plan,
    input: Queue<Packet>,
    output: Queue<Packet>,
    pool: Arc<Mutex<Vec<Payload>>>,
    tap: Option<Tap>,
    traces: Mutex<Vec<Mark>>,
    late: AtomicU64,
}
impl MediaPath {
    fn audio_span(&self, start: u64, units: usize) -> Result<Span> {
        let end = start.checked_add(units as u64).ok_or(Fault::Limit)?;
        Ok(Span::new(
            self.format.time(self.plan.origin, start)?,
            self.format.time(self.plan.origin, end)?,
        )?)
    }
    fn packet(&self, slot: Slot, block: Block) -> Packet {
        Packet {
            slot,
            marks: Mark {
                block,
                planned_source_ns: None,
                source_ns: 0,
                queued_ns: 0,
                compute_start_ns: 0,
                compute_end_ns: 0,
                ready_ns: 0,
                consumed_ns: 0,
                target_ns: None,
                late_ns: 0,
                cause: None,
            },
        }
    }

    fn source(&self, source: &mut dyn Source, control: &Control) -> Result<()> {
        let mut index = 0_u64;
        let mut seq = 0_u64;
        let mut previous_end = self.plan.origin;
        while !control.stopping() {
            control.check()?;
            let mut slot = Slot::take(&self.pool)?;
            let planned = self
                .plan
                .software_clock
                .map(|clock| {
                    u32::try_from(seq)
                        .ok()
                        .and_then(|n| clock.block_period.checked_mul(n))
                        .and_then(|delay| control.0.clock_epoch.get().unwrap().checked_add(delay))
                        .ok_or(Fault::Limit)
                })
                .transpose()?;
            if let Some(time) = planned {
                control.wait_until(time)?;
            }
            if control.stopping() {
                break;
            }
            let Some(input) = source.read(slot.get_mut(), control)? else {
                break;
            };
            let units = input.units;
            let start = index;
            index = index.checked_add(units as u64).ok_or(Fault::Limit)?;
            control.0.counts.produced.fetch_add(units as u64, Relaxed);
            let validate = || -> Result<Span> {
                let span = match (self.format, input.interval) {
                    (Format::Audio { .. }, None) => self.audio_span(start, units)?,
                    (Format::Visual { .. }, Some(span))
                        if span.start() == previous_end && span.end() > span.start() =>
                    {
                        span
                    }
                    _ => return Err(invalid("invalid source time or discontinuity")),
                };
                if units > self.plan.max_units
                    || self.plan.expected_units.is_some_and(|n| index > n)
                {
                    return Err(invalid("source exceeded negotiated range"));
                }
                slot.get().validate(self.format, units, self.bytes)?;
                Ok(span)
            };
            let interval = match validate() {
                Ok(span) => span,
                Err(fault) => {
                    self.reject(control, start, index);
                    return Err(fault);
                }
            };
            previous_end = interval.end();
            let mut packet = self.packet(
                slot,
                Block {
                    run: control.id(),
                    sequence: seq,
                    start,
                    units,
                    interval,
                    tail: false,
                },
            );
            packet.marks.planned_source_ns =
                planned.map(|t| t.duration_since(control.0.started).as_nanos() as u64);
            packet.marks.source_ns = control.stamp();
            if let Err(fault) = self
                .input
                .push(packet, control, self.plan.non_waiting, |packet| {
                    packet.marks.queued_ns = control.stamp();
                    control.0.counts.accepted.fetch_add(units as u64, Relaxed);
                })
            {
                self.reject(control, start, index);
                return Err(fault);
            }
            seq += 1;
        }
        if !control.stopping() && self.plan.expected_units.is_some_and(|n| n != index) {
            return Err(invalid("source ended before expected range"));
        }
        Ok(())
    }

    fn reject(&self, control: &Control, start: u64, end: u64) {
        control.0.counts.rejected.fetch_add(end - start, Relaxed);
        *control.0.rejected_range.lock().unwrap() = Some((start, end));
    }

    fn transform(
        &self,
        mut packet: Packet,
        stages: &mut [Box<dyn Computation>],
        control: &Control,
    ) -> Result<()> {
        let block = packet.marks.block;
        block.require_run(control.id())?;
        packet.marks.compute_start_ns = control.stamp();
        if !block.tail {
            control.apply(block, stages)?;
        }
        for stage in stages {
            stage.process(&block, packet.slot.get_mut(), control)?;
            packet
                .slot
                .get()
                .validate(self.format, block.units, self.bytes)?;
            control.check()?;
        }
        packet.marks.compute_end_ns = control.stamp();
        if !block.tail {
            control
                .0
                .counts
                .processed
                .fetch_add(block.units as u64, Relaxed);
        }
        self.output.push(packet, control, false, |packet| {
            packet.marks.ready_ns = control.stamp()
        })
    }

    fn compute(
        &self,
        stages: &mut [Box<dyn Computation>],
        tail: u64,
        control: &Control,
    ) -> Result<()> {
        let mut end = 0;
        let mut sequence = 0;
        while let Some(packet) = self.input.pop(control)? {
            end = packet.marks.block.start + packet.marks.block.units as u64;
            sequence = packet.marks.block.sequence + 1;
            self.transform(packet, stages, control)?;
        }
        {
            let mut params = control.0.parameters.lock().unwrap();
            params.closed = true;
            if !params.pending.is_empty() {
                return Err(invalid("run ended before scheduled parameter"));
            }
        }
        let mut remaining = if end == 0 { 0 } else { tail };
        while remaining > 0 {
            let units = remaining.min(self.plan.max_units as u64) as usize;
            let mut slot = Slot::take(&self.pool)?;
            slot.get_mut().audio()?.fill(0.0);
            let packet = self.packet(
                slot,
                Block {
                    run: control.id(),
                    sequence,
                    start: end,
                    units,
                    interval: self.audio_span(end, units)?,
                    tail: true,
                },
            );
            self.transform(packet, stages, control)?;
            end += units as u64;
            sequence += 1;
            remaining -= units as u64;
        }
        for stage in stages.iter_mut().rev() {
            stage.deactivate(control)?;
        }
        Ok(())
    }

    fn consume(&self, sink: &mut dyn Sink, control: &Control) -> Result<()> {
        while let Some(mut packet) = self.output.pop(control)? {
            let marks = &mut packet.marks;
            if let Some((clock, planned)) = self.plan.software_clock.zip(marks.planned_source_ns) {
                let lead = clock
                    .block_period
                    .checked_mul(clock.consumer_lead)
                    .ok_or(Fault::Limit)?;
                let target = Duration::from_nanos(planned)
                    .checked_add(lead)
                    .ok_or(Fault::Limit)?;
                control.wait_until(control.0.started.checked_add(target).ok_or(Fault::Limit)?)?;
                marks.target_ns = Some(u64::try_from(target.as_nanos()).map_err(|_| Fault::Limit)?);
            }
            marks.block.require_run(control.id())?;
            control.check()?;
            marks.consumed_ns = control.stamp();
            if let Some(target) = marks.target_ns {
                marks.late_ns = marks.consumed_ns.saturating_sub(target);
                if marks.late_ns as u128 > self.plan.software_clock.unwrap().tolerance.as_nanos() {
                    self.late.fetch_add(1, Relaxed);
                    marks.cause = Some(if marks.source_ns > target {
                        "source"
                    } else if marks.compute_end_ns > target {
                        "compute_or_input_queue"
                    } else if marks.ready_ns > target {
                        "output_queue"
                    } else {
                        "consumer_wake_or_backlog"
                    });
                }
            }
            sink.write(&marks.block, packet.slot.get(), control)?;
            let counts = &control.0.counts;
            let total = if marks.block.tail {
                &counts.tail
            } else {
                &counts.delivered
            };
            total.fetch_add(marks.block.units as u64, Relaxed);
            if marks.block.sequence.is_multiple_of(self.plan.trace_stride) {
                let mut trace = self.traces.lock().unwrap();
                if trace.len() < self.plan.trace_limit {
                    trace.push(marks.clone());
                }
            }
            if let Some(tap) = &self.tap {
                tap.deliver(&packet, control);
            }
        }
        Ok(())
    }
}

pub struct Run {
    control: Control,
    worker: Option<JoinHandle<Report>>,
}
impl Run {
    pub fn is_finished(&self) -> bool {
        self.worker.as_ref().is_none_or(JoinHandle::is_finished)
    }
    pub fn control(&self) -> Control {
        self.control.clone()
    }
    pub fn join(mut self) -> Result<Report> {
        self.worker
            .take()
            .unwrap()
            .join()
            .map_err(|_| Fault::Worker("runtime coordinator panicked".into()))
    }
}
impl Drop for Run {
    fn drop(&mut self) {
        if let Some(worker) = self.worker.take() {
            self.control.cancel();
            let _ = worker.join();
        }
    }
}

fn execute(control: &Control, f: impl FnOnce() -> Result<()>) {
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(Ok(())) => (),
        Ok(Err(error)) => control.fail(error),
        Err(_) => control.fail(Fault::Worker("extension panicked".into())),
    }
}

const DEFAULT_BLOCK_BYTES: usize = 16 * 1024 * 1024;
const MAX_POOL_BYTES: usize = 256 * 1024 * 1024;

/// Negotiated raw media allocation, excluding bounded scheduler and diagnostic metadata.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct MediaLayout {
    pub block_bytes: usize,
    pub queue_depth: usize,
    pub monitor_depth: usize,
    pub main_slots: usize,
    pub monitor_slots: usize,
    pub main_bytes: usize,
    pub monitor_bytes: usize,
    pub total_bytes: usize,
}

/// Check format and budgets without allocating or accessing the source.
pub fn media_layout(
    format: Format,
    plan: &Plan,
    monitor_depth: Option<usize>,
    block_budget: usize,
) -> Result<MediaLayout> {
    let bytes = format.block_bytes(plan.max_units)?;
    if !(1..=1024).contains(&plan.depth)
        || monitor_depth.is_some_and(|n| !(1..=1024).contains(&n))
        || bytes > block_budget
    {
        return Err(Fault::Limit);
    }
    let main_slots = 2 * plan.depth + 3;
    let monitor_slots = monitor_depth.map_or(0, |n| n + 2);
    let main_bytes = bytes.checked_mul(main_slots).ok_or(Fault::Limit)?;
    let monitor_bytes = bytes.checked_mul(monitor_slots).ok_or(Fault::Limit)?;
    let total_bytes = main_bytes.checked_add(monitor_bytes).ok_or(Fault::Limit)?;
    if total_bytes > plan.byte_budget || total_bytes > MAX_POOL_BYTES {
        return Err(Fault::Limit);
    }
    Ok(MediaLayout {
        block_bytes: bytes,
        queue_depth: plan.depth,
        monitor_depth: monitor_depth.unwrap_or(0),
        main_slots,
        monitor_slots,
        main_bytes,
        monitor_bytes,
        total_bytes,
    })
}

pub fn launch(
    plan: Plan,
    source: impl Source + 'static,
    stages: Vec<Box<dyn Computation>>,
    sink: impl Sink + 'static,
    monitor: Option<Monitor>,
) -> Result<Run> {
    launch_with_block_budget(plan, source, stages, sink, monitor, DEFAULT_BLOCK_BYTES)
}

/// Launch with an explicit per-block budget and the plan's separate total media budget.
pub fn launch_with_block_budget(
    plan: Plan,
    mut source: impl Source + 'static,
    mut stages: Vec<Box<dyn Computation>>,
    mut sink: impl Sink + 'static,
    mut monitor: Option<Monitor>,
    block_budget: usize,
) -> Result<Run> {
    let format = source.format();
    let layout = media_layout(
        format,
        &plan,
        monitor.as_ref().map(|m| m.depth),
        block_budget,
    )?;
    if stages.len() > 32
        || plan.trace_limit > 16_384
        || plan.trace_stride == 0
        || plan
            .software_clock
            .is_some_and(|c| c.block_period.is_zero())
    {
        return Err(Fault::Limit);
    }
    for stage in &stages {
        stage.negotiate(format, plan.max_units)?;
    }
    let declared: Vec<_> = stages.iter().map(|stage| stage.capability()).collect();
    sink.validate_history(&declared)?;
    let pool = |n| -> Result<_> {
        let mut storage = Vec::new();
        storage.try_reserve_exact(n).map_err(|_| Fault::Limit)?;
        for _ in 0..n {
            storage.push(Payload::allocate(format, layout.block_bytes)?);
        }
        Ok(Arc::new(Mutex::new(storage)))
    };
    let tap = monitor
        .as_ref()
        .map(|m| -> Result<Tap> {
            Ok(Tap {
                queue: Queue::new(m.depth),
                detached: Arc::new(AtomicBool::new(false)),
                delivered: AtomicU64::new(0),
                missing: Mutex::new(None),
                pool: pool(layout.monitor_slots)?,
            })
        })
        .transpose()?;
    let path = MediaPath {
        format,
        bytes: layout.block_bytes,
        budget: layout.total_bytes,
        input: Queue::new(plan.depth),
        output: Queue::new(plan.depth),
        pool: pool(layout.main_slots)?,
        tap,
        traces: Mutex::new(Vec::with_capacity(plan.trace_limit)),
        late: AtomicU64::new(0),
        plan,
    };
    let control = Control(
        Arc::new(Shared {
            id: path.plan.id,
            stages: stages.len(),
            started: Instant::now(),
            clock_epoch: OnceLock::new(),
            running: AtomicBool::new(false),
            cancelled: AtomicBool::new(false),
            state: Mutex::default(),
            parameters: Mutex::default(),
            counts: Counters::default(),
            rejected_range: Mutex::default(),
        }),
        None,
    );
    let ctl = control.clone();
    let worker = thread::Builder::new()
        .name("tom-continuous".into())
        .spawn(move || {
            let mut capabilities = Vec::new();
            execute(&ctl, || {
                let mut tail = 0_u64;
                for stage in &mut stages {
                    ctl.check()?;
                    stage.activate(format, path.plan.max_units, &ctl)?;
                    let capability = stage.capability();
                    let extra = match capability.tail {
                        Tail::Zero => 0,
                        Tail::Finite(units) => units,
                        Tail::Unknown if path.plan.clip_unknown_tail => 0,
                        Tail::Unknown => {
                            return Err(invalid(
                                "unknown algorithm tail requires explicit clipping",
                            ));
                        }
                    };
                    capabilities.push(capability);
                    tail = tail.checked_add(extra).ok_or(Fault::Limit)?;
                }
                if tail > path.plan.max_tail_units
                    || (tail != 0 && matches!(format, Format::Visual { .. }))
                {
                    return Err(Fault::Limit);
                }
                sink.validate_history(&capabilities)?;
                ctl.0.clock_epoch.set(Instant::now()).unwrap();
                ctl.0.running.store(true, Relaxed);
                thread::scope(|scope| {
                    scope.spawn(|| {
                        execute(&ctl, || path.source(&mut source, &ctl));
                        path.input.close();
                    });
                    scope.spawn(|| {
                        execute(&ctl, || path.compute(&mut stages, tail, &ctl));
                        path.output.close();
                    });
                    if let (Some(tap), Some(monitor)) = (&path.tap, &mut monitor) {
                        scope.spawn(|| {
                            let branch = Control(ctl.0.clone(), Some(tap.detached.clone()));
                            while let Ok(Some(packet)) = tap.queue.pop(&branch) {
                                let marks = &packet.marks;
                                let write = catch_unwind(AssertUnwindSafe(|| {
                                    monitor.sink.write(&marks.block, packet.slot.get(), &branch)
                                }));
                                if !matches!(write, Ok(Ok(()))) {
                                    tap.miss(marks.block.start);
                                    break;
                                }
                                tap.delivered.fetch_add(marks.block.units as u64, Relaxed);
                            }
                            if tap.detached.load(Relaxed) {
                                tap.miss(tap.delivered.load(Relaxed));
                            }
                        });
                    }
                    execute(&ctl, || path.consume(&mut sink, &ctl));
                    if let Some(tap) = &path.tap {
                        tap.queue.close();
                    }
                });
                let mut state = ctl.0.state.lock().unwrap();
                if state.fault.is_none() {
                    let result = catch_unwind(AssertUnwindSafe(|| sink.finish()));
                    state.fault = match result {
                        Ok(Ok(())) => None,
                        Ok(Err(reason)) => Some(reason),
                        Err(_) => Some(Fault::Worker("sink finalization panicked".into())),
                    };
                }
                state.done = true;
                Ok(())
            });
            let mut state = ctl.0.state.lock().unwrap();
            state.done = true;
            ctl.0.running.store(false, Relaxed);
            let mut parameters = ctl.0.parameters.lock().unwrap();
            parameters.closed = true;
            let (a, af) = path.input.stats();
            let (b, bf) = path.output.stats();
            let progress = ctl.progress();
            Report {
                capabilities,
                parameter_count: parameters.applied_count,
                recent_parameters: parameters.recent.drain(..).collect(),
                id: ctl.id(),
                end: match &state.fault {
                    Some(fault) => End::Failed(fault.clone()),
                    None if state.stop => End::Stopped,
                    None => End::Eos,
                },
                progress,
                in_queue_unprocessed: progress.accepted - progress.processed,
                accepted_undelivered: progress.accepted - progress.delivered,
                not_produced: path
                    .plan
                    .expected_units
                    .map(|n| n.saturating_sub(progress.produced)),
                rejected_range: *ctl.0.rejected_range.lock().unwrap(),
                peaks: [a, b],
                full_events: [af, bf],
                allocated_media_bytes: path.budget,
                monitor_peak: path.tap.as_ref().map_or(0, |tap| tap.queue.stats().0),
                monitor_delivered_units: path
                    .tap
                    .as_ref()
                    .map_or(0, |tap| tap.delivered.load(Relaxed)),
                monitor_missing_from: path
                    .tap
                    .as_ref()
                    .and_then(|tap| *tap.missing.lock().unwrap()),
                elapsed_ns: ctl.stamp(),
                late_blocks: path.late.load(Relaxed),
                traces: std::mem::take(&mut *path.traces.lock().unwrap()),
            }
        })?;
    Ok(Run {
        control,
        worker: Some(worker),
    })
}
