//! Structured engine events delivered to a host-supplied [`EventSink`].

use std::sync::Arc;

use serde::{Deserialize, Serialize};

/// Structured events emitted during engine execution.
///
/// Events are optional; hosts opt in through `HostBridge::with_event_sink` or
/// `Config::with_event_sink`. They are intended for logging, progress UI, and
/// task orchestration without polling return values.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum EngineEvent {
    HttpStarted {
        source_url: String,
        method: String,
        url: String,
    },
    HttpFinished {
        source_url: String,
        method: String,
        url: String,
        status: Option<u16>,
        error: Option<String>,
        elapsed_ms: u64,
    },
    BrowserStarted {
        source_url: Option<String>,
        request_id: Option<String>,
        url: String,
        wait_for_user: bool,
        has_script: bool,
    },
    BrowserFinished {
        source_url: Option<String>,
        request_id: Option<String>,
        url: String,
        status: Option<u16>,
        error: Option<String>,
    },
    VerificationCodeRequested {
        source_url: Option<String>,
        image_url: String,
    },
    JsLog {
        source_url: Option<String>,
        message: String,
    },
    Progress {
        operation: String,
        source_url: String,
        page: Option<i32>,
        message: Option<String>,
    },
    Warning {
        operation: String,
        source_url: String,
        message: String,
    },
}

/// Host callback for structured engine events.
pub trait EventSink: Send + Sync {
    fn emit(&self, event: EngineEvent);
}

pub(crate) type SharedEventSink = Arc<dyn EventSink>;

pub(crate) fn emit(sink: Option<&SharedEventSink>, event: EngineEvent) {
    if let Some(sink) = sink {
        sink.emit(event);
    }
}

pub(crate) fn browser_started(
    host: &crate::host::HostBridge,
    source_url: Option<String>,
    url: &str,
    wait_for_user: bool,
    has_script: bool,
    request_id: Option<&str>,
) {
    let sink = host.event_sink();
    emit(
        sink.as_ref(),
        EngineEvent::BrowserStarted {
            source_url,
            request_id: request_id.map(str::to_string),
            url: url.to_string(),
            wait_for_user,
            has_script,
        },
    );
}

pub(crate) fn browser_finished(
    host: &crate::host::HostBridge,
    source_url: Option<String>,
    url: &str,
    result: &crate::error::Result<crate::host::BrowserResponse>,
    request_id: Option<&str>,
) {
    let sink = host.event_sink();
    match result {
        Ok(response) => emit(
            sink.as_ref(),
            EngineEvent::BrowserFinished {
                source_url,
                request_id: request_id.map(str::to_string),
                url: url.to_string(),
                status: Some(if response.status == 0 {
                    200
                } else {
                    response.status
                }),
                error: None,
            },
        ),
        Err(error) => emit(
            sink.as_ref(),
            EngineEvent::BrowserFinished {
                source_url,
                request_id: request_id.map(str::to_string),
                url: url.to_string(),
                status: None,
                error: Some(error.to_string()),
            },
        ),
    }
}

pub(crate) fn verification_requested(
    host: &crate::host::HostBridge,
    source_url: Option<String>,
    image_url: &str,
) {
    let sink = host.event_sink();
    emit(
        sink.as_ref(),
        EngineEvent::VerificationCodeRequested {
            source_url,
            image_url: image_url.to_string(),
        },
    );
}

pub(crate) fn progress(
    host: &crate::host::HostBridge,
    operation: &str,
    source_url: &str,
    page: Option<i32>,
) {
    let sink = host.event_sink();
    emit(
        sink.as_ref(),
        EngineEvent::Progress {
            operation: operation.to_string(),
            source_url: source_url.to_string(),
            page,
            message: None,
        },
    );
}

pub(crate) fn warnings(
    host: &crate::host::HostBridge,
    operation: &str,
    source_url: &str,
    warnings: &[String],
) {
    let sink = host.event_sink();
    for warning in warnings {
        emit(
            sink.as_ref(),
            EngineEvent::Warning {
                operation: operation.to_string(),
                source_url: source_url.to_string(),
                message: warning.clone(),
            },
        );
    }
}
