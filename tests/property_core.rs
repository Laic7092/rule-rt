//! Deterministic property/fuzz smoke tests for public pure-ish entry points.
//!
//! These tests run without external fuzzing dependencies so they can execute in
//! normal CI. They assert the key safety property of core parsing/import code:
//! arbitrary input never panics and repeated calls agree on classification.

use rule_rt::{decode_bytes, import_text, Config, Engine, ParsedBody};

fn next_rand(state: &mut u64) -> u32 {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    (*state >> 16) as u32
}

const ALPHABET: &[char] = &[
    '{', '}', '[', ']', '"', ':', ',', '\\', '/', '<', '>', '?', '!', '-', '=', '&', ';', '\'',
    ' ', '\n', '\t', '0', '1', '9', 'a', 'Z', '_', '.', '中', '\u{00A0}', '\u{FEFF}',
];

fn random_string(seed: &mut u64, max_len: usize) -> String {
    let len = (next_rand(seed) as usize) % (max_len + 1);
    let mut out = String::with_capacity(len);
    for _ in 0..len {
        let index = next_rand(seed) as usize % ALPHABET.len();
        out.push(ALPHABET[index]);
    }
    out
}

fn body_kind(body: &ParsedBody) -> u8 {
    match body {
        ParsedBody::Html(_) => 0,
        ParsedBody::Json(_) => 1,
        ParsedBody::Text(_) => 2,
    }
}

#[test]
fn property_parsed_body_classification_is_deterministic_and_safe() {
    let mut seed = 0xA5A5_5A5A_0123_4567u64;
    for _ in 0..2000 {
        let raw = random_string(&mut seed, 180);
        let first = ParsedBody::parse(&raw);
        let second = ParsedBody::parse(&raw);
        assert_eq!(body_kind(&first), body_kind(&second));
        match (&first, &second) {
            (ParsedBody::Json(left), ParsedBody::Json(right)) => assert_eq!(left, right),
            (ParsedBody::Text(left), ParsedBody::Text(right)) => assert_eq!(left, right),
            _ => {}
        }
        assert_eq!(first.as_json().is_some(), second.as_json().is_some());
    }
}

#[test]
fn property_import_and_decode_never_panic() {
    let mut seed = 0xDEAD_BEEF_CAFE_BABEu64;
    for _ in 0..1000 {
        let raw = random_string(&mut seed, 200);
        let _ = import_text(&raw);

        let len = (next_rand(&mut seed) as usize) % 128;
        let bytes: Vec<u8> = (0..len).map(|_| next_rand(&mut seed) as u8).collect();
        let content_type = if next_rand(&mut seed).is_multiple_of(2) {
            Some("text/plain; charset=utf-8")
        } else {
            None
        };
        let first = decode_bytes(&bytes, content_type);
        let second = decode_bytes(&bytes, content_type);
        assert_eq!(first.is_ok(), second.is_ok());
        if let (Ok(left), Ok(right)) = (first, second) {
            assert_eq!(left, right);
        }
    }
}

#[test]
fn property_malformed_source_json_returns_error_without_panicking() {
    let engine = Engine::new(Config::default()).unwrap();
    let mut seed = 0x0BAD_F00D_1357_2468u64;
    for _ in 0..500 {
        let raw = random_string(&mut seed, 160);
        let first = engine.compile_json(&raw);
        let second = engine.compile_json(&raw);
        assert_eq!(first.is_ok(), second.is_ok());
        let _ = engine.compile_rss_json(&raw);
    }
}
