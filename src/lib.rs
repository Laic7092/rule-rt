#![cfg_attr(not(all(feature = "js", feature = "http")), allow(dead_code))]

//! Native Legado-compatible book-source engine.
//!
//! Scope of this crate: compile Legado source rules into native plans and run
//! them, using a native rule engine plus a small QuickJS sandbox for sources
//! whose rules require JavaScript. It does not emulate a JVM, Rhino, or Android.

mod async_runtime;
mod browser;
mod cancel;
mod compile;
mod convert;
mod dom;
mod engine;
mod error;
mod event;
mod host;
mod http;
mod import;
mod js;
mod json_lenient;
mod native_js;
mod net_core;
mod parse_core;
mod pipeline;
mod rate_limit;
mod replace;
#[cfg(feature = "js")]
mod replace_js;
mod replace_protect;
mod request;
mod review;
mod rss;
mod rule;
mod session;
mod spec;
mod store;

pub use async_runtime::TaskScope;
pub use cancel::CancelToken;
pub use compile::{
    Capability, CompileReport, CompiledRssSource, CompiledSource, Issue, IssueKind, RunMode,
};
pub use convert::legacy_book_source_to_native_js;
pub use dom::{Item, ParsedBody};
pub use engine::{Config, Engine, DEFAULT_MAX_RESPONSE_BYTES};
pub use error::{Error, ErrorInfo, Result};
pub use event::{EngineEvent, EventSink};
pub use host::{
    BrowserCapability, BrowserCompletion, BrowserRequest, BrowserResponse, HostBridge,
    HttpCompletion, HttpRequest, HttpResponse, HttpTransport, VerificationCompletion,
};
pub use http::FetchedBytes;
pub use import::{
    decode_bytes, import_inline, import_text, is_remote, parse_share_text, split_sources,
    ImportKind, ImportLink, ImportOrigin, Imported,
};
pub use js::JsConfig;
pub use replace::{
    apply as apply_replace_rules, replace_all_with_js, FailedRule, ReplaceContext, ReplaceOutcome,
    ReplaceRule, ReplaceTarget, RuleRef, SkippedRule, DEFAULT_RULE_TIMEOUT_MS,
};
pub use session::{OperationHandle, RssSession, SourceSession};
pub use spec::{
    Book, BookInfoRule, BookSource, Chapter, ContentOutcome, ContentRule, ExploreEntry,
    MediaConfig, MediaKind, MediaResource, ReviewDetailPage, ReviewItem, ReviewPageLocals,
    ReviewRule, ReviewSummary, RssArticle, RssFeed, RssSource, SearchBook, SearchRule,
    SourceVariable, TocOutcome, TocRule,
};
pub use store::{
    CacheStore, CookieStore, MemoryCacheStore, MemoryCookieStore, MemoryVariableStore,
    VariableStore,
};
