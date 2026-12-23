#![cfg_attr(not(feature = "js"), allow(dead_code))]

//! Native Legado-compatible book-source engine.
//!
//! Scope of this crate: compile Legado source rules into native plans and run
//! them, using a native rule engine plus a small QuickJS sandbox for sources
//! whose rules require JavaScript. It does not emulate a JVM, Rhino, or Android.

mod browser;
mod cancel;
mod compile;
mod dom;
mod engine;
mod error;
mod event;
mod host;
mod http;
mod js;
mod json_lenient;
mod rate_limit;
mod request;
mod review;
mod rss;
mod rule;
mod spec;
mod store;
mod task;

pub use browser::{BrowserBroker, BrowserHandshakeQueue, BrowserHandshakeRequest};
pub use cancel::CancelToken;
pub use compile::{
    Capability, CompileReport, CompiledRssSource, CompiledSource, Issue, IssueKind, RunMode,
};
pub use dom::{Item, ParsedBody};
pub use engine::{Config, Engine};
pub use error::{Error, Result};
pub use event::{EngineEvent, EventSink};
pub use host::{
    BrowserCapability, BrowserRequest, BrowserResponse, HostBridge, HttpRequest, HttpResponse,
    HttpTransport,
};
pub use http::FetchedBytes;
pub use js::JsConfig;
pub use spec::{
    Book, BookInfoRule, BookSource, Chapter, ContentOutcome, ContentRule, ExploreEntry,
    MediaConfig, MediaKind, MediaResource, ReviewDetailPage, ReviewItem, ReviewPageLocals,
    ReviewRule, ReviewSummary, RssArticle, RssFeed, RssSource, SearchBook, SearchRule, TocOutcome,
    TocRule,
};
pub use store::{
    CacheStore, CookieStore, MemoryCacheStore, MemoryCookieStore, MemoryVariableStore,
    VariableStore,
};
pub use task::TaskScope;
