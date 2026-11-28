//! Real execution and transport boundaries for the local harness viewer.
use super::{
    store::journal::Journal,
    types::{Run, RunState, now},
};
use serde_json::{Value, json};
use std::{
    future::Future,
    sync::Arc,
    time::{Duration, Instant},
};

tokio::task_local! {
    static TRACE: Trace;
}

#[derive(Clone)]
pub(crate) struct Trace {
    journal: Arc<Journal>,
    run: Run,
    request_id: Option<String>,
    call_id: Option<String>,
}

impl Trace {
    pub(crate) fn new(journal: &Arc<Journal>, run: &Run) -> Self {
        Self {
            journal: journal.clone(),
            run: run.clone(),
            request_id: None,
            call_id: None,
        }
    }

    pub(super) fn with_request(mut self, id: &str) -> Self {
        self.request_id = Some(id.into());
        self
    }

    pub(super) fn with_call(mut self, id: &str) -> Self {
        self.call_id = Some(id.into());
        self
    }

    pub(super) fn scoped<F: Future>(self, future: F) -> impl Future<Output = F::Output> {
        TRACE.scope(self, future)
    }

    fn event(&self, kind: &str, id: &str, base: &Value, extra: Value, observed_at: Option<&str>) {
        let Some(mut data) = base.as_object().cloned() else {
            return;
        };
        if let Some(fields) = extra.as_object() {
            data.extend(fields.clone());
        }
        data.insert("traceVersion".into(), json!(1));
        data.insert("spanId".into(), json!(id));
        data.insert(
            "observedAt".into(),
            json!(observed_at.map(str::to_owned).unwrap_or_else(now)),
        );
        if let Some(id) = &self.request_id {
            data.insert("requestId".into(), json!(id));
        }
        if let Some(id) = &self.call_id {
            data.insert("callId".into(), json!(id));
        }
        if let Err(error) = self.journal.emit(&self.run, kind, Value::Object(data)) {
            log::debug!("无法写入本轮观测事件：{error}");
        }
    }

    pub(super) fn activity(&self, node: &'static str, label: &str) -> Span {
        self.activity_at(node, label, None)
    }

    pub(crate) fn activity_at(&self, node: &'static str, label: &str, stamp: Option<&str>) -> Span {
        let mut span = Span::new(self, "activity", json!({"nodeId":node,"label":label}));
        span.start(stamp);
        span
    }

    pub(super) async fn observe<T>(
        &self,
        node: &'static str,
        label: &str,
        future: impl Future<Output = crate::Result<T>>,
    ) -> crate::Result<T> {
        let mut span = self.activity(node, label);
        let result = future.await;
        span.finish(result_outcome(&result), Value::Null);
        result
    }

    pub(super) fn handoff(&self, from: &str, to: &str, transport: &str, stamp: Option<&str>) {
        self.event(
            "trace.transfer.observed",
            &uuid::Uuid::new_v4().to_string(),
            &json!({"from":from,"to":to,"transport":transport}),
            Value::Null,
            stamp,
        );
    }
}

pub(super) fn current() -> Option<Trace> {
    TRACE.try_with(Clone::clone).ok()
}

pub(super) fn result_outcome<T>(result: &crate::Result<T>) -> &'static str {
    match result {
        Ok(_) => "ok",
        Err(crate::error::Error::Cancelled) => "cancelled",
        Err(_) => "failed",
    }
}

pub(super) fn run_outcome(result: &crate::Result<()>, state: RunState) -> &'static str {
    if result.is_err() {
        return result_outcome(result);
    }
    match state {
        RunState::Answered | RunState::Succeeded => "ok",
        RunState::Blocked => "blocked",
        RunState::Partial => "partial",
        RunState::NeedsReview => "needsReview",
        RunState::Cancelled => "cancelled",
        RunState::Failed => "failed",
        _ => "ended",
    }
}

pub(crate) struct Span {
    trace: Trace,
    id: String,
    channel: &'static str,
    base: Value,
    started: bool,
    finished: bool,
}

impl Span {
    fn new(trace: &Trace, channel: &'static str, base: Value) -> Self {
        Self {
            trace: trace.clone(),
            id: uuid::Uuid::new_v4().to_string(),
            channel,
            base,
            started: false,
            finished: false,
        }
    }

    fn event(&self, phase: &str, data: Value, stamp: Option<&str>) {
        let kind = format!("trace.{}.{}", self.channel, phase);
        self.trace.event(&kind, &self.id, &self.base, data, stamp);
    }

    fn start(&mut self, stamp: Option<&str>) {
        if self.started {
            return;
        }
        self.started = true;
        self.event("started", Value::Null, stamp);
    }

    pub(crate) fn finish(&mut self, outcome: &str, data: Value) {
        self.finish_at(outcome, data, None);
    }

    pub(super) fn finish_at(&mut self, outcome: &str, mut data: Value, stamp: Option<&str>) {
        if !self.started || self.finished {
            return;
        }
        self.finished = true;
        if !data.is_object() {
            data = json!({});
        }
        data["outcome"] = json!(outcome);
        self.event("finished", data, stamp);
    }

    pub(super) fn leave_unfinished(&mut self) {
        self.finished = true;
    }
}

impl Drop for Span {
    fn drop(&mut self) {
        self.finish("interrupted", Value::Null);
    }
}

/// Tracks observed application bytes. The first nonempty read is the start boundary.
pub(super) struct BodyTrace {
    span: Span,
    bytes: usize,
    last_sample: Option<Instant>,
}

impl BodyTrace {
    pub(super) fn from_upstream() -> Option<Self> {
        let trace = current()?;
        Some(Self {
            span: Span::new(
                &trace,
                "transfer",
                json!({"from":"upstream-llm","to":"model-gateway","transport":"HTTP 响应体"}),
            ),
            bytes: 0,
            last_sample: None,
        })
    }

    pub(super) fn received(&mut self, count: usize) {
        if count == 0 {
            return;
        }
        self.span.start(None);
        self.bytes = self.bytes.saturating_add(count);
        if self
            .last_sample
            .is_none_or(|last| last.elapsed() >= Duration::from_millis(250))
        {
            self.last_sample = Some(Instant::now());
            self.span
                .event("progress", json!({"bytesTransferred":self.bytes}), None);
        }
    }

    pub(super) fn finish(&mut self, outcome: &str) {
        self.span
            .finish(outcome, json!({"bytesTransferred":self.bytes}));
    }
}
