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
pub(crate) const MAX_REDIRECTS: usize = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ContentEncoding {
    Gzip,
    Deflate,
    Brotli,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CompressionAction {
    /// Nothing to undo; keep decoded response bytes and headers as-is.
    Raw,
    /// Decode these encodings in the order they were applied (the last one in
    /// the header is undone first), then strip stale encoding headers.
    Decode(Vec<ContentEncoding>),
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

/// Returns the configured limit when a body of `len` bytes exceeds it.
pub(crate) fn exceeds_body_limit(len: usize, limit: Option<usize>) -> Option<usize> {
    limit.filter(|limit| len > *limit)
}

pub(crate) fn body_too_large_message(limit: usize) -> String {
    format!("response body exceeds limit of {limit} bytes")
}

pub(crate) fn effective_timeout(default: Duration, ms: Option<u64>) -> Duration {
    explicit_timeout_ms(ms).unwrap_or(default)
}

/// Remaining time in a request-wide timeout budget. `None` means the budget
/// is exhausted; retry waits and attempts share this single budget.
pub(crate) fn remaining_timeout_budget(timeout: Duration, elapsed: Duration) -> Option<Duration> {
    timeout
        .checked_sub(elapsed)
        .filter(|remaining| !remaining.is_zero())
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
    let mut encodings = Vec::new();
    for part in value.split(',') {
        match part.trim().to_ascii_lowercase().as_str() {
            "gzip" | "x-gzip" => encodings.push(ContentEncoding::Gzip),
            "deflate" => encodings.push(ContentEncoding::Deflate),
            "br" => encodings.push(ContentEncoding::Brotli),
            "" | "identity" => {}
            // Unknown encodings are not silently half-decoded: keep the body
            // and headers untouched so the caller can inspect/report them.
            _ => return CompressionAction::Raw,
        }
    }
    if encodings.is_empty() {
        CompressionAction::Raw
    } else {
        CompressionAction::Decode(encodings)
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

/// Domain matching for cookies. Host-only cookies require an exact host;
/// domain cookies also match subdomains on a label boundary.
pub(crate) fn cookie_domain_matches(request_host: &str, domain: &str, host_only: bool) -> bool {
    let request_host = request_host
        .trim()
        .trim_end_matches('.')
        .to_ascii_lowercase();
    let domain = domain
        .trim()
        .trim_start_matches('.')
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if request_host.is_empty() || domain.is_empty() {
        return false;
    }
    if request_host == domain {
        return true;
    }
    !host_only
        && request_host.len() > domain.len()
        && request_host.ends_with(&domain)
        && request_host.as_bytes()[request_host.len() - domain.len() - 1] == b'.'
}

/// RFC 6265-style path matching with a segment boundary.
pub(crate) fn cookie_path_matches(request_path: &str, cookie_path: &str) -> bool {
    if cookie_path.is_empty() {
        return false;
    }
    if request_path == cookie_path {
        return true;
    }
    if !request_path.starts_with(cookie_path) {
        return false;
    }
    cookie_path.ends_with('/') || request_path.as_bytes().get(cookie_path.len()) == Some(&b'/')
}

/// RFC 6265 default-path algorithm for a request URL path.
pub(crate) fn default_cookie_path(request_path: &str) -> String {
    if !request_path.starts_with('/') {
        return "/".to_string();
    }
    match request_path.rfind('/') {
        Some(0) | None => "/".to_string(),
        Some(index) => request_path[..index].to_string(),
    }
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
    let mut search = 0usize;
    while let Some(rel) = lower[search..].find("<meta") {
        let start = search + rel;
        let after = start + "<meta".len();
        if lower
            .as_bytes()
            .get(after)
            .is_some_and(|byte| !byte.is_ascii_whitespace() && *byte != b'/' && *byte != b'>')
        {
            search = after;
            continue;
        }
        let Some(end_rel) = head[start..].find('>') else {
            break;
        };
        let end = start + end_rel;
        let tag = &head[start..end];
        let tag_lower = tag.to_ascii_lowercase();
        let Some(idx) = tag_lower.find("charset=") else {
            search = end + 1;
            continue;
        };
        let rest = &tag[idx + "charset=".len()..];
        let rest = rest.trim_start_matches([' ', '\t', '\r', '\n', '"', '\'']);
        let charset: String = rest
            .chars()
            .take_while(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_'))
            .collect();
        if !charset.is_empty() {
            return Some(charset);
        }
        search = end + 1;
    }
    None
}

enum DeflateAttempt {
    Decoded(Vec<u8>),
    Invalid(String),
    TooLarge(usize),
}

fn read_deflate_attempt(reader: impl std::io::Read, limit: Option<usize>) -> DeflateAttempt {
    use std::io::Read;

    let probe = limit.map(|limit| u64::try_from(limit).unwrap_or(u64::MAX).saturating_add(1));
    let mut out = Vec::new();
    let result = match probe {
        Some(probe) => reader.take(probe).read_to_end(&mut out),
        None => {
            let mut reader = reader;
            reader.read_to_end(&mut out)
        }
    };
    match result {
        Ok(_) => {
            if let Some(limit) = exceeds_body_limit(out.len(), limit) {
                DeflateAttempt::TooLarge(limit)
            } else {
                DeflateAttempt::Decoded(out)
            }
        }
        Err(error) => DeflateAttempt::Invalid(error.to_string()),
    }
}

pub(crate) fn decode_deflate_body_with_limit(
    bytes: &[u8],
    limit: Option<usize>,
) -> Result<Vec<u8>> {
    use flate2::read::{DeflateDecoder, ZlibDecoder};

    match read_deflate_attempt(ZlibDecoder::new(bytes), limit) {
        DeflateAttempt::Decoded(out) => return Ok(out),
        DeflateAttempt::TooLarge(limit) => return Err(Error::Http(body_too_large_message(limit))),
        DeflateAttempt::Invalid(_) => {}
    }
    match read_deflate_attempt(DeflateDecoder::new(bytes), limit) {
        DeflateAttempt::Decoded(out) => Ok(out),
        DeflateAttempt::TooLarge(limit) => Err(Error::Http(body_too_large_message(limit))),
        DeflateAttempt::Invalid(error) => Err(Error::Http(format!("read deflate body: {error}"))),
    }
}

fn read_compressed_attempt(reader: impl std::io::Read, limit: Option<usize>) -> DeflateAttempt {
    read_deflate_attempt(reader, limit)
}

fn read_limited_body(
    reader: impl std::io::Read,
    limit: Option<usize>,
    label: &str,
) -> Result<Vec<u8>> {
    match read_compressed_attempt(reader, limit) {
        DeflateAttempt::Decoded(out) => Ok(out),
        DeflateAttempt::TooLarge(limit) => Err(Error::Http(body_too_large_message(limit))),
        DeflateAttempt::Invalid(error) => Err(Error::Http(format!("read {label} body: {error}"))),
    }
}

pub(crate) fn decode_content_encoded_body_with_limit(
    bytes: &[u8],
    encodings: &[ContentEncoding],
    limit: Option<usize>,
) -> Result<Vec<u8>> {
    use flate2::read::GzDecoder;

    let mut current = bytes.to_vec();
    for encoding in encodings.iter().rev() {
        current = match encoding {
            ContentEncoding::Deflate => decode_deflate_body_with_limit(&current, limit)?,
            ContentEncoding::Gzip => {
                read_limited_body(GzDecoder::new(current.as_slice()), limit, "gzip")?
            }
            ContentEncoding::Brotli => read_limited_body(
                brotli::Decompressor::new(current.as_slice(), 4096),
                limit,
                "brotli",
            )?,
        };
    }
    Ok(current)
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
        assert_eq!(MAX_REDIRECTS, 10);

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
        assert_eq!(
            remaining_timeout_budget(Duration::from_millis(500), Duration::from_millis(100)),
            Some(Duration::from_millis(400))
        );
        assert_eq!(
            remaining_timeout_budget(Duration::from_millis(500), Duration::from_millis(500)),
            None
        );
        assert_eq!(
            remaining_timeout_budget(Duration::from_millis(500), Duration::from_millis(900)),
            None
        );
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
            CompressionAction::Decode(vec![ContentEncoding::Gzip, ContentEncoding::Deflate])
        );
        assert_eq!(
            compression_action(true, Some("GZIP")),
            CompressionAction::Decode(vec![ContentEncoding::Gzip])
        );
        assert_eq!(
            compression_action(true, Some("br, gzip")),
            CompressionAction::Decode(vec![ContentEncoding::Brotli, ContentEncoding::Gzip])
        );
        assert_eq!(
            compression_action(true, Some("identity")),
            CompressionAction::Raw
        );
        assert_eq!(
            compression_action(true, Some("gzip, unknown")),
            CompressionAction::Raw
        );
    }

    #[test]
    fn stacked_content_encodings_are_decoded_in_reverse_order() {
        use flate2::write::{DeflateEncoder, GzEncoder};
        use flate2::Compression;
        use std::io::Write;

        let payload = b"stacked encoding payload";
        // Server applied gzip first, then deflate: header is "gzip, deflate".
        let mut gzip = GzEncoder::new(Vec::new(), Compression::default());
        gzip.write_all(payload).unwrap();
        let gzip = gzip.finish().unwrap();
        let mut deflate = DeflateEncoder::new(Vec::new(), Compression::default());
        deflate.write_all(&gzip).unwrap();
        let deflate = deflate.finish().unwrap();
        let decoded = decode_content_encoded_body_with_limit(
            &deflate,
            &[ContentEncoding::Gzip, ContentEncoding::Deflate],
            None,
        )
        .unwrap();
        assert_eq!(decoded, payload);
    }

    #[test]
    fn meta_charset_sniffing_only_reads_meta_tags() {
        let gbk = encoding_rs::GBK.encode("中文").0.into_owned();
        let mut page = b"<html><head><script>var u='?charset=gbk';</script></head><body>".to_vec();
        page.extend_from_slice("中文".as_bytes());
        page.extend_from_slice(b"</body></html>");
        assert_eq!(
            decode_body(&page, Some("text/html"), None),
            "<html><head><script>var u='?charset=gbk';</script></head><body>中文</body></html>"
        );

        let mut declared = b"<html><head><meta charset=gbk></head><body>".to_vec();
        declared.extend_from_slice(&gbk);
        assert_eq!(
            decode_body(&declared, Some("text/html"), None),
            "<html><head><meta charset=gbk></head><body>中文"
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
    fn body_size_limit_is_optional_and_inclusive() {
        assert_eq!(exceeds_body_limit(10, None), None);
        assert_eq!(exceeds_body_limit(10, Some(10)), None);
        assert_eq!(exceeds_body_limit(11, Some(10)), Some(10));
        assert!(body_too_large_message(10).contains("10"));
    }

    #[test]
    fn deflate_decoder_handles_zlib_and_raw_streams_and_errors() {
        use flate2::write::{DeflateEncoder, ZlibEncoder};
        use flate2::Compression;

        let payload = b"deflate payload repeated repeated repeated";

        let mut zlib = ZlibEncoder::new(Vec::new(), Compression::default());
        zlib.write_all(payload).unwrap();
        let zlib = zlib.finish().unwrap();
        assert_eq!(
            decode_deflate_body_with_limit(&zlib, None).unwrap(),
            payload
        );

        let mut raw = DeflateEncoder::new(Vec::new(), Compression::default());
        raw.write_all(payload).unwrap();
        let raw = raw.finish().unwrap();
        assert_eq!(decode_deflate_body_with_limit(&raw, None).unwrap(), payload);

        assert!(decode_deflate_body_with_limit(b"not deflate", None).is_err());

        let limited = decode_deflate_body_with_limit(&zlib, Some(payload.len() - 1)).unwrap_err();
        assert!(limited.to_string().contains("exceeds limit"), "{limited}");
        assert_eq!(
            decode_deflate_body_with_limit(&zlib, Some(payload.len())).unwrap(),
            payload
        );
    }

    fn next_rand(state: &mut u64) -> u32 {
        *state ^= *state << 13;
        *state ^= *state >> 7;
        *state ^= *state << 17;
        (*state >> 16) as u32
    }

    #[test]
    fn property_decoders_never_panic_on_arbitrary_input() {
        let mut seed = 0x1234_5678_9ABC_DEF0u64;
        for _ in 0..1000 {
            let len = (next_rand(&mut seed) % 96) as usize;
            let bytes: Vec<u8> = (0..len).map(|_| next_rand(&mut seed) as u8).collect();
            let content_type = match next_rand(&mut seed) % 4 {
                0 => None,
                1 => Some("text/html; charset=gbk"),
                2 => Some("application/xml; charset=utf-16"),
                _ => Some("text/plain"),
            };
            let forced = match next_rand(&mut seed) % 3 {
                0 => None,
                1 => Some("gb18030"),
                _ => Some("utf-8"),
            };
            let first = decode_body(&bytes, content_type, forced);
            let second = decode_body(&bytes, content_type, forced);
            assert_eq!(first, second);
            let _ = decode_deflate_body_with_limit(&bytes, Some(64));
            let _ = decode_deflate_body_with_limit(&bytes, None);
        }
    }

    #[test]
    fn property_compression_decision_is_deterministic() {
        let cases = [
            (false, Some("gzip")),
            (false, None),
            (true, None),
            (true, Some("identity")),
            (true, Some("gzip")),
            (true, Some("BR, gzip")),
            (true, Some("deflate")),
            (true, Some("gzip, deflate")),
            (true, Some("unknown, br")),
        ];
        for (transparent, encoding) in cases {
            let action = compression_action(transparent, encoding);
            assert_eq!(action, compression_action(transparent, encoding));
            if !transparent {
                assert_eq!(action, CompressionAction::Raw);
            }
            let lower = encoding.unwrap_or("").to_ascii_lowercase();
            if !transparent && !lower.is_empty() {
                assert_eq!(action, CompressionAction::Raw);
            }
            if transparent
                && lower.split(',').any(|part| part.trim() == "deflate")
                && !lower
                    .split(',')
                    .any(|part| !matches!(part.trim(), "deflate" | "gzip" | "br" | "identity" | ""))
            {
                let CompressionAction::Decode(encodings) = &action else {
                    panic!("expected decode, got {action:?}");
                };
                assert!(encodings.contains(&ContentEncoding::Deflate));
            }
        }
    }

    #[test]
    fn property_header_layers_always_respect_override_order() {
        let mut seed = 0xF00D_BEEF_1234_5678u64;
        let names = ["A", "B", "Cookie", "Range"];
        for _ in 0..300 {
            let mut make = || {
                let mut map = HashMap::new();
                for name in names {
                    if next_rand(&mut seed).is_multiple_of(2) {
                        map.insert(name.to_string(), format!("v{}", next_rand(&mut seed) % 10));
                    }
                }
                map
            };
            let base = make();
            let dynamic = make();
            let login = make();
            let request = make();
            let merged = merge_header_layers(&base, &dynamic, &login, &request);
            for (name, value) in &base {
                assert!(merged.contains_key(name));
                if !dynamic.contains_key(name)
                    && !login.contains_key(name)
                    && !request.contains_key(name)
                {
                    assert_eq!(merged.get(name), Some(value));
                }
            }
            for (name, value) in &request {
                assert_eq!(merged.get(name), Some(value));
            }
            for (name, value) in &login {
                if !request.contains_key(name) {
                    assert_eq!(merged.get(name), Some(value));
                }
            }
            if let Some(cookie) = request.get("Cookie") {
                let mut copy = merged.clone();
                insert_cookie_if_absent(&mut copy, "store=1");
                assert_eq!(copy.get("Cookie"), Some(cookie));
            }
        }
    }

    #[test]
    fn cookie_domain_path_and_default_path_follow_boundaries() {
        assert!(cookie_domain_matches("example.com", "example.com", true));
        assert!(!cookie_domain_matches(
            "sub.example.com",
            "example.com",
            true
        ));
        assert!(cookie_domain_matches(
            "sub.example.com",
            ".example.com",
            false
        ));
        assert!(!cookie_domain_matches(
            "badexample.com",
            "example.com",
            false
        ));
        assert!(!cookie_domain_matches(
            "example.com.evil",
            "example.com",
            false
        ));
        assert!(!cookie_domain_matches("", "example.com", false));
        assert!(cookie_path_matches("/a/b", "/a"));
        assert!(cookie_path_matches("/a", "/a"));
        assert!(cookie_path_matches("/a/b", "/"));
        assert!(cookie_path_matches("/a/b", "/a/"));
        assert!(!cookie_path_matches("/ab", "/a"));
        assert!(!cookie_path_matches("/", "/a"));
        assert_eq!(default_cookie_path("/a/b/c"), "/a/b");
        assert_eq!(default_cookie_path("/a"), "/");
        assert_eq!(default_cookie_path("/"), "/");
        assert_eq!(default_cookie_path("relative"), "/");
    }
}
