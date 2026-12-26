//! Asynchronous browser/WebView capability dispatch.

use std::time::Duration;

use crate::error::{Error, Result};
use crate::event;
use crate::host::{BrowserRequest, BrowserResponse, HostBridge};
use crate::net_core::{body_too_large_message, exceeds_body_limit};

pub(crate) fn browser_request(
    host: &HostBridge,
    source_url: Option<String>,
    mut request: BrowserRequest,
    open: bool,
    max_response_bytes: Option<usize>,
) -> Result<BrowserResponse> {
    let Some(browser) = host.browser() else {
        return Err(Error::UnsupportedRule {
            rule: "webView".to_string(),
            reason: "browser requests require a host BrowserCapability".to_string(),
        });
    };
    let request_url = request.url.clone();
    let wait_for_user = open || request.wait_for_user;
    let has_script = request
        .script
        .as_deref()
        .is_some_and(|script| !script.trim().is_empty());
    let event_url = request.url.clone();
    let parent_cancel = crate::cancel::current();
    let request_cancel = parent_cancel
        .as_ref()
        .map(crate::cancel::CancelToken::child)
        .unwrap_or_default();
    request.cancel = Some(request_cancel.clone());
    let timeout = request
        .timeout_ms
        .filter(|ms| *ms > 0)
        .map(|ms| Duration::from_millis(ms.min(120_000)));
    event::browser_started(
        host,
        source_url.clone(),
        &event_url,
        wait_for_user,
        has_script,
        None,
    );
    let result =
        crate::async_runtime::wait_for_completion(timeout, "browser request", move |done| {
            if open {
                browser.open(request, done);
            } else {
                browser.render(request, done);
            }
        })
        .and_then(|response| {
            if let Some(limit) = exceeds_body_limit(response.html.len(), max_response_bytes) {
                let url = if response.final_url.trim().is_empty() {
                    request_url.as_str()
                } else {
                    response.final_url.as_str()
                };
                return Err(Error::Http(format!(
                    "browser response for {url}: {}",
                    body_too_large_message(limit)
                )));
            }
            Ok(response)
        });
    if result.is_err() {
        request_cancel.cancel();
    }
    event::browser_finished(host, source_url, &event_url, &result, None);
    result
}

pub(crate) fn browser_verification_code(
    host: &HostBridge,
    source_url: Option<String>,
    image_url: &str,
) -> Result<String> {
    let Some(browser) = host.browser() else {
        return Err(Error::UnsupportedRule {
            rule: "getVerificationCode".to_string(),
            reason: "browser capability is not configured".to_string(),
        });
    };
    event::verification_requested(host, source_url, image_url);
    let image = image_url.to_string();
    crate::async_runtime::wait_for_completion(None, "verification code", move |done| {
        browser.verification_code(&image, done);
    })
}
