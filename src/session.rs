//! Reusable compiled-source sessions that spawn typed engine tasks.

use std::sync::Arc;

use crate::compile::{CompiledRssSource, CompiledSource};
use crate::error::Result;
use crate::http::FetchedBytes;
use crate::spec::{
    Book, Chapter, ContentOutcome, ExploreEntry, MediaResource, RssArticle, RssFeed, SearchBook,
    TocOutcome,
};
use crate::task::{TaskBroker, TaskHandle};

/// A compiled book source that can launch typed operations on a task broker.
#[derive(Clone)]
pub struct SourceSession {
    source: Arc<CompiledSource>,
    broker: Arc<TaskBroker>,
}

impl SourceSession {
    pub fn new(source: CompiledSource, broker: Arc<TaskBroker>) -> Self {
        Self {
            source: Arc::new(source),
            broker,
        }
    }

    pub fn compiled(&self) -> &CompiledSource {
        &self.source
    }

    pub fn broker(&self) -> Arc<TaskBroker> {
        self.broker.clone()
    }

    /// Spawn a custom operation against the shared compiled source.
    pub fn spawn<T, F>(&self, operation: F) -> Result<TaskHandle<T>>
    where
        T: Send + 'static,
        F: FnOnce(&CompiledSource) -> Result<T> + Send + 'static,
    {
        let source = self.source.clone();
        TaskHandle::spawn(self.broker.clone(), move || operation(&source))
    }

    pub fn explore_entries(&self) -> Result<TaskHandle<Vec<ExploreEntry>>> {
        self.spawn(|source| source.explore_entries())
    }

    pub fn explore(&self, entry: ExploreEntry, page: i32) -> Result<TaskHandle<Vec<SearchBook>>> {
        self.spawn(move |source| source.explore(&entry, page))
    }

    pub fn search(&self, key: impl Into<String>, page: i32) -> Result<TaskHandle<Vec<SearchBook>>> {
        let key = key.into();
        self.spawn(move |source| source.search(&key, page))
    }

    pub fn info(&self, book_url: impl Into<String>) -> Result<TaskHandle<Book>> {
        let book_url = book_url.into();
        self.spawn(move |source| source.info(&book_url))
    }

    pub fn toc(&self, book: Book) -> Result<TaskHandle<Vec<Chapter>>> {
        self.spawn(move |source| source.toc(&book))
    }

    pub fn toc_outcome(&self, book: Book) -> Result<TaskHandle<TocOutcome>> {
        self.spawn(move |source| source.toc_outcome(&book))
    }

    pub fn content(&self, book: Book, chapter: Chapter) -> Result<TaskHandle<String>> {
        self.spawn(move |source| source.content(&book, &chapter))
    }

    pub fn content_outcome(
        &self,
        book: Book,
        chapter: Chapter,
    ) -> Result<TaskHandle<ContentOutcome>> {
        self.spawn(move |source| source.content_outcome(&book, &chapter))
    }

    pub fn decode_cover_url(&self, cover_url: impl Into<String>) -> Result<TaskHandle<String>> {
        let cover_url = cover_url.into();
        self.spawn(move |source| source.decode_cover_url(&cover_url))
    }

    pub fn fetch_bytes(&self, url: impl Into<String>) -> Result<TaskHandle<FetchedBytes>> {
        let url = url.into();
        self.spawn(move |source| source.fetch_bytes(&url))
    }

    pub fn download_resources(&self, book: Book) -> Result<TaskHandle<Vec<MediaResource>>> {
        self.spawn(move |source| source.download_resources(&book))
    }
}

/// A compiled RSS source that can launch typed operations on a task broker.
#[derive(Clone)]
pub struct RssSession {
    source: Arc<CompiledRssSource>,
    broker: Arc<TaskBroker>,
}

impl RssSession {
    pub fn new(source: CompiledRssSource, broker: Arc<TaskBroker>) -> Self {
        Self {
            source: Arc::new(source),
            broker,
        }
    }

    pub fn compiled(&self) -> &CompiledRssSource {
        &self.source
    }

    pub fn broker(&self) -> Arc<TaskBroker> {
        self.broker.clone()
    }

    pub fn spawn<T, F>(&self, operation: F) -> Result<TaskHandle<T>>
    where
        T: Send + 'static,
        F: FnOnce(&CompiledRssSource) -> Result<T> + Send + 'static,
    {
        let source = self.source.clone();
        TaskHandle::spawn(self.broker.clone(), move || operation(&source))
    }

    pub fn sort_entries(&self) -> Result<TaskHandle<Vec<ExploreEntry>>> {
        self.spawn(|source| source.sort_entries())
    }

    pub fn articles(
        &self,
        sort_name: impl Into<String>,
        sort_url: impl Into<String>,
        page: i32,
        key: Option<String>,
    ) -> Result<TaskHandle<RssFeed>> {
        let sort_name = sort_name.into();
        let sort_url = sort_url.into();
        self.spawn(move |source| source.articles(&sort_name, &sort_url, page, key.as_deref()))
    }

    pub fn articles_for_entry(
        &self,
        entry: ExploreEntry,
        page: i32,
        key: Option<String>,
    ) -> Result<TaskHandle<RssFeed>> {
        self.spawn(move |source| source.articles_for_entry(&entry, page, key.as_deref()))
    }

    pub fn content(&self, article: RssArticle) -> Result<TaskHandle<String>> {
        self.spawn(move |source| source.content(&article))
    }

    pub fn decode_cover_url(&self, cover_url: impl Into<String>) -> Result<TaskHandle<String>> {
        let cover_url = cover_url.into();
        self.spawn(move |source| source.decode_cover_url(&cover_url))
    }
}
