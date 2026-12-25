//! Pure network and response-decoding decisions.
//!
//! This module contains the deterministic part of the HTTP layer: retry and
//! timeout policy, header layering, compression/decoding decisions, and body
//! decoding. I/O, clock, cancellation, cookies, and events stay in the effect
//! shell (`http.rs` / host transports).

use std::collections::HashMap;
use std::time::Duration;

use crate::error::{Error, Result};

pub(crate) const MAX_RETRIES: u32 = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CompressionAction {
    /// Nothing to undo; keep decoded response bytes and headers as-is.
    Raw,
    /// Transparently inflate a raw/zlib deflate body and strip encoding headers.
    Deflate,
    /// The transport already decoded gzip/br; only strip stale encoding headers.
    PassthroughCompressed,
}

pub(crate) fn resolve_retry_count(method: &str, retry: Option<u32>) -> usize {
    if let Some(value) = retry {
        return value.min(MAX_RETRIES) as usize;
    }
    let method = method.trim();
    if method.eq_ignore_ascii_case("GET") || method.eq_ignore_ascii_case("HEAD") {
        2
    } else {
        0
    }
}

/// Retry only transient failures. Client errors such as 429 already ask the
/// caller to slow down; hammering them with blind retries deepens throttling.
pub(crate) fn is_retryable_status(status: u16) -> bool {
    matches!(status, 408 | 425 | 500 | 502 | 503 | 504)
}

pub(crate) fn retry_delay(attempt: usize) -> Duration {
    Duration::from_millis(100 * (attempt as u64 + 1))
}

pub(crate) fn explicit_timeout_ms(ms: Option<u64>) -> Option<Duration> {
    ms.filter(|value| *value > 0)
        .map(|value| Duration::from_millis(value.min(i32::MAX as u64)))
}

pub(crate) fn effective_timeout(default: Duration, ms: Option<u64>) -> Duration {
    explicit_timeout_ms(ms).unwrap_or(default)
}

pub(crate) fn has_header(headers: &HashMap<String, String>, needle: &str) -> bool {
    headers.keys().any(|name| name.eq_ignore_ascii_case(needle))
}

pub(crate) fn has_request_header(
    default_headers: &HashMap<String, String>,
    request_headers: &HashMap<String, String>,
    needle: &str,
) -> bool {
    has_header(default_headers, needle) || has_header(request_headers, needle)
}

/// Transparent response decoding is only enabled when the caller did not
/// explicitly ask for `Accept-Encoding` or `Range`.
pub(crate) fn transparent_decoding_enabled(
    default_headers: &HashMap<String, String>,
    request_headers: &HashMap<String, String>,
) -> bool {
    !has_request_header(default_headers, request_headers, "accept-encoding")
        && !has_request_header(default_headers, request_headers, "range")
}

pub(crate) fn compression_action(
    transparent: bool,
    content_encoding: Option<&str>,
) -> CompressionAction {
    if !transparent {
        return CompressionAction::Raw;
    }
    let Some(value) = content_encoding else {
        return CompressionAction::Raw;
    };
    let lower = value.to_ascii_lowercase();
    let mut compressed = false;
    for part in lower.split(',') {
        match part.trim() {
            "deflate" => return CompressionAction::Deflate,
            "gzip" | "br" => compressed = true,
            _ => {}
        }
    }
    if compressed {
        CompressionAction::PassthroughCompressed
    } else {
        CompressionAction::Raw
    }
}

pub(crate) fn strip_content_encoding_headers(headers: &mut HashMap<String, String>) {
    headers.retain(|name, _| {
        !name.eq_ignore_ascii_case("content-encoding")
            && !name.eq_ignore_ascii_case("content-length")
    });
}

pub(crate) fn merge_header_layers(
    base: &HashMap<String, String>,
    dynamic: &HashMap<String, String>,
    login: &HashMap<String, String>,
    request: &HashMap<String, String>,
) -> HashMap<String, String> {
    let mut merged = base.clone();
    merged.extend(dynamic.iter().map(|(k, v)| (k.clone(), v.clone())));
    merged.extend(login.iter().map(|(k, v)| (k.clone(), v.clone())));
    merged.extend(request.iter().map(|(k, v)| (k.clone(), v.clone())));
    merged
}

pub(crate) fn insert_cookie_if_absent(headers: &mut HashMap<String, String>, cookie: &str) {
    if cookie.trim().is_empty() || has_header(headers, "cookie") {
        return;
    }
    headers.insert("Cookie".to_string(), cookie.to_string());
}

/// Combines duplicate `Set-Cookie` headers with newlines and keeps the last
/// value for every other duplicate header.
pub(crate) fn push_response_header(
    headers: &mut HashMap<String, String>,
    key: String,
    value: String,
) {
    if key.eq_ignore_ascii_case("set-cookie") && headers.contains_key(&key) {
        let combined = headers.entry(key).or_default();
        if !combined.is_empty() {
            combined.push('\n');
        }
        combined.push_str(&value);
    } else {
        headers.insert(key, value);
    }
}

pub(crate) fn is_xml_content_type(value: &str) -> bool {
    let mime = value
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    (mime.starts_with("application/") || mime.starts_with("text/"))
        && (mime.ends_with("/xml") || mime.ends_with("+xml"))
}

pub(crate) fn ensure_xml_declaration(body: String, content_type: Option<&str>) -> String {
    if content_type.is_some_and(is_xml_content_type)
        && !body
            .trim_start()
            .get(..5)
            .is_some_and(|head| head.eq_ignore_ascii_case("<?xml"))
    {
        format!("<?xml version=\"1.0\"?>{body}")
    } else {
        body
    }
}

pub(crate) fn decode_body(
    bytes: &[u8],
    content_type: Option<&str>,
    forced_charset: Option<&str>,
) -> String {
    if let Some(label) = forced_charset.filter(|label| !label.trim().is_empty()) {
        if let Some(encoding) = encoding_rs::Encoding::for_label(label.trim().as_bytes()) {
            let (text, _, _) = encoding.decode(bytes);
            return text.into_owned();
        }
    }
    if let Some((encoding, _bom_len)) = encoding_rs::Encoding::for_bom(bytes) {
        let (text, _, _) = encoding.decode(bytes);
        return text.into_owned();
    }
    if let Some(label) = content_type.and_then(content_type_charset) {
        if let Some(encoding) = encoding_rs::Encoding::for_label(label.trim().as_bytes()) {
            let (text, _, _) = encoding.decode(bytes);
            return text.into_owned();
        }
    }
    if let Some(label) = sniff_meta_charset(bytes) {
        if let Some(encoding) = encoding_rs::Encoding::for_label(label.as_bytes()) {
            let (text, _, _) = encoding.decode(bytes);
            return text.into_owned();
        }
    }
    if let Ok(text) = std::str::from_utf8(bytes) {
        return text.to_string();
    }
    let (text, _, _) = encoding_rs::GB18030.decode(bytes);
    text.into_owned()
}

fn content_type_charset(content_type: &str) -> Option<&str> {
    content_type.split(';').find_map(|part| {
        let part = part.trim();
        let lower = part.to_ascii_lowercase();
        let prefix_len = "charset=".len();
        if lower.starts_with("charset=") {
            Some(part[prefix_len..].trim_matches(['"', '\'']))
        } else {
            None
        }
    })
}

fn sniff_meta_charset(bytes: &[u8]) -> Option<String> {
    let head_len = bytes.len().min(4096);
    let head = String::from_utf8_lossy(&bytes[..head_len]);
    let lower = head.to_ascii_lowercase();
    let idx = lower.find("charset=")?;
    let rest = &head[idx + "charset=".len()..];
    let rest = rest.trim_start_matches([' ', '"', '\'']);
    let charset: String = rest
        .chars()
        .take_while(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_'))
        .collect();
    (!charset.is_empty()).then_some(charset)
}

pub(crate) fn decode_deflate_body(bytes: &[u8]) -> Result<Vec<u8>> {
    use flate2::read::{DeflateDecoder, ZlibDecoder};
    use std::io::Read;

    let mut out = Vec::new();
    if ZlibDecoder::new(bytes).read_to_end(&mut out).is_ok() {
        return Ok(out);
    }
    out.clear();
    DeflateDecoder::new(bytes)
        .read_to_end(&mut out)
        .map_err(|error| Error::Http(format!("read deflate body: {error}")))?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn headers(items: &[(&str, &str)]) -> HashMap<String, String> {
        items
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn retry_policy_is_pure_and_bounded() {
        assert_eq!(resolve_retry_count("GET", None), 2);
        assert_eq!(resolve_retry_count(" head ", None), 2);
        assert_eq!(resolve_retry_count("POST", None), 0);
        assert_eq!(resolve_retry_count("GET", Some(0)), 0);
        assert_eq!(resolve_retry_count("GET", Some(50)), MAX_RETRIES as usize);

        assert!(is_retryable_status(408));
        assert!(is_retryable_status(425));
        assert!(is_retryable_status(503));
        assert!(!is_retryable_status(429));
        assert!(!is_retryable_status(501));

        assert_eq!(retry_delay(0), Duration::from_millis(100));
        assert_eq!(retry_delay(3), Duration::from_millis(400));
    }

    #[test]
    fn timeout_resolution_clamps_and_ignores_zero() {
        let default = Duration::from_secs(8);
        assert_eq!(effective_timeout(default, None), default);
        assert_eq!(effective_timeout(default, Some(0)), default);
        assert_eq!(
            effective_timeout(default, Some(500)),
            Duration::from_millis(500)
        );
        assert_eq!(
            effective_timeout(default, Some(u64::MAX)),
            Duration::from_millis(i32::MAX as u64)
        );
        assert_eq!(explicit_timeout_ms(Some(0)), None);
        assert_eq!(explicit_timeout_ms(Some(1)), Some(Duration::from_millis(1)));
    }

    #[test]
    fn header_layers_override_in_order_and_cookie_respects_case() {
        let base = headers(&[("User-Agent", "base"), ("Cookie", "a=1")]);
        let dynamic = headers(&[("User-Agent", "dynamic"), ("X-Dyn", "1")]);
        let login = headers(&[("X-Login", "yes"), ("User-Agent", "login")]);
        let request = headers(&[("User-Agent", "request")]);

        let merged = merge_header_layers(&base, &dynamic, &login, &request);
        assert_eq!(
            merged.get("User-Agent").map(String::as_str),
            Some("request")
        );
        assert_eq!(merged.get("X-Dyn").map(String::as_str), Some("1"));
        assert_eq!(merged.get("X-Login").map(String::as_str), Some("yes"));
        assert_eq!(merged.get("Cookie").map(String::as_str), Some("a=1"));

        let mut no_cookie = headers(&[("X", "1")]);
        insert_cookie_if_absent(&mut no_cookie, "   ");
        assert!(!has_header(&no_cookie, "cookie"));
        insert_cookie_if_absent(&mut no_cookie, "b=2");
        assert_eq!(no_cookie.get("Cookie").map(String::as_str), Some("b=2"));
        insert_cookie_if_absent(&mut no_cookie, "c=3");
        assert_eq!(no_cookie.get("Cookie").map(String::as_str), Some("b=2"));
    }

    #[test]
    fn transparent_decoding_respects_explicit_request_headers() {
        let empty = HashMap::new();
        let range = headers(&[("Range", "bytes=0-10")]);
        let accept = headers(&[("accept-encoding", "identity")]);
        let default_accept = headers(&[("Accept-Encoding", "gzip")]);

        assert!(transparent_decoding_enabled(&empty, &empty));
        assert!(!transparent_decoding_enabled(&empty, &range));
        assert!(!transparent_decoding_enabled(&empty, &accept));
        assert!(!transparent_decoding_enabled(&default_accept, &empty));

        assert_eq!(
            compression_action(false, Some("gzip")),
            CompressionAction::Raw
        );
        assert_eq!(compression_action(true, None), CompressionAction::Raw);
        assert_eq!(
            compression_action(true, Some("gzip, deflate")),
            CompressionAction::Deflate
        );
        assert_eq!(
            compression_action(true, Some("GZIP")),
            CompressionAction::PassthroughCompressed
        );
        assert_eq!(
            compression_action(true, Some("br, gzip")),
            CompressionAction::PassthroughCompressed
        );
        assert_eq!(
            compression_action(true, Some("identity")),
            CompressionAction::Raw
        );
    }

    #[test]
    fn decoded_body_prefers_forced_charset_then_bom_then_headers_then_meta() {
        let gbk = encoding_rs::GBK.encode("中文").0.into_owned();
        assert_eq!(decode_body(&gbk, None, Some("gbk")), "中文");
        assert_eq!(
            decode_body(&gbk, Some("text/html; charset=gbk"), None),
            "中文"
        );
        assert_eq!(
            decode_body(&gbk, Some("text/html; CHARSET=\"gbk\""), None),
            "中文"
        );
        assert_eq!(
            decode_body(&gbk, Some("text/html; charset=utf-8"), Some("gbk")),
            "中文"
        );

        let mut html = b"<meta charset=gbk>".to_vec();
        html.extend_from_slice(&gbk);
        assert_eq!(
            decode_body(&html, Some("text/html"), None),
            "<meta charset=gbk>中文"
        );

        let mut bom = vec![0xEF, 0xBB, 0xBF];
        bom.extend_from_slice("hello".as_bytes());
        assert_eq!(decode_body(&bom, None, None), "hello");

        assert_eq!(decode_body(b"plain ascii", None, None), "plain ascii");
    }

    #[test]
    fn xml_declaration_is_added_only_for_xml_content() {
        let html = || " html ".to_string();
        assert_eq!(
            ensure_xml_declaration(html(), Some("text/html; charset=utf-8")),
            html()
        );
        assert_eq!(
            ensure_xml_declaration(" <rss/>".to_string(), Some("application/rss+xml")),
            "<?xml version=\"1.0\"?> <rss/>"
        );
        assert_eq!(
            ensure_xml_declaration(
                " <?xml version=\"1.0\"?><rss/>".to_string(),
                Some("text/xml")
            ),
            " <?xml version=\"1.0\"?><rss/>"
        );
        assert_eq!(
            ensure_xml_declaration(" <rss/>".to_string(), None),
            " <rss/>"
        );
    }

    #[test]
    fn response_headers_combine_set_cookie_and_replace_others() {
        let mut out = HashMap::new();
        push_response_header(&mut out, "set-cookie".into(), "a=1".into());
        push_response_header(&mut out, "set-cookie".into(), "b=2".into());
        push_response_header(&mut out, "content-type".into(), "text/html".into());
        push_response_header(&mut out, "content-type".into(), "text/plain".into());
        assert_eq!(out.get("set-cookie").map(String::as_str), Some("a=1\nb=2"));
        assert_eq!(
            out.get("content-type").map(String::as_str),
            Some("text/plain")
        );
    }

    #[test]
    fn deflate_decoder_handles_zlib_and_raw_streams_and_errors() {
        use flate2::write::{DeflateEncoder, ZlibEncoder};
        use flate2::Compression;

        let payload = b"deflate payload repeated repeated repeated";

        let mut zlib = ZlibEncoder::new(Vec::new(), Compression::default());
        zlib.write_all(payload).unwrap();
        let zlib = zlib.finish().unwrap();
        assert_eq!(decode_deflate_body(&zlib).unwrap(), payload);

        let mut raw = DeflateEncoder::new(Vec::new(), Compression::default());
        raw.write_all(payload).unwrap();
        let raw = raw.finish().unwrap();
        assert_eq!(decode_deflate_body(&raw).unwrap(), payload);

        assert!(decode_deflate_body(b"not deflate").is_err());
    }
}
