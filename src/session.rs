//! Callback-based async sessions for launching typed engine operations.

use std::sync::Arc;

use crate::cancel::CancelToken;
use crate::compile::{CompiledRssSource, CompiledSource};
use crate::error::{Error, Result};
use crate::http::FetchedBytes;
use crate::spec::{
    Book, Chapter, ContentOutcome, ExploreEntry, MediaResource, RssArticle, RssFeed, SearchBook,
    TocOutcome,
};

/// Cancellation handle for an operation launched by [`SourceSession`] or
/// [`RssSession`]. Dropping the handle does not cancel the operation; call
/// [`OperationHandle::cancel`] explicitly.
#[derive(Clone)]
pub struct OperationHandle {
    cancel: CancelToken,
}

impl OperationHandle {
    pub fn cancel(&self) {
        self.cancel.cancel();
    }

    pub fn token(&self) -> CancelToken {
        self.cancel.clone()
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }
}

/// A compiled book source that launches non-blocking typed operations on its
/// worker pool. Completion is delivered through the callback; hosts never
/// poll a broker and never block their event loop.
#[derive(Clone)]
pub struct SourceSession {
    source: Arc<CompiledSource>,
}

impl SourceSession {
    pub fn new(source: CompiledSource) -> Self {
        Self {
            source: Arc::new(source),
        }
    }

    pub fn compiled(&self) -> &CompiledSource {
        &self.source
    }

    /// Launch a custom operation against the shared compiled source.
    pub fn spawn<T, F>(
        &self,
        operation: F,
        done: impl FnOnce(Result<T>) + Send + 'static,
    ) -> Result<OperationHandle>
    where
        T: Send + 'static,
        F: FnOnce(&CompiledSource) -> Result<T> + Send + 'static,
    {
        let source = self.source.clone();
        let workers = self.source.runtime.workers.clone();
        let cancel = CancelToken::new();
        let worker_cancel = cancel.clone();
        workers.spawn(move || {
            let _guard = crate::cancel::enter(worker_cancel.clone());
            let result = if worker_cancel.is_cancelled() {
                Err(Error::Cancelled)
            } else {
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| operation(&source)))
                    .unwrap_or_else(|_| {
                        Err(Error::Host("source operation worker panicked".to_string()))
                    })
            };
            done(result);
        })?;
        Ok(OperationHandle { cancel })
    }

    pub fn explore_entries(
        &self,
        done: impl FnOnce(Result<Vec<ExploreEntry>>) + Send + 'static,
    ) -> Result<OperationHandle> {
        self.spawn(|source| source.explore_entries(), done)
    }

    pub fn explore(
        &self,
        entry: ExploreEntry,
        page: i32,
        done: impl FnOnce(Result<Vec<SearchBook>>) + Send + 'static,
    ) -> Result<OperationHandle> {
        self.spawn(move |source| source.explore(&entry, page), done)
    }

    pub fn search(
        &self,
        key: impl Into<String>,
        page: i32,
        done: impl FnOnce(Result<Vec<SearchBook>>) + Send + 'static,
    ) -> Result<OperationHandle> {
        let key = key.into();
        self.spawn(move |source| source.search(&key, page), done)
    }

    pub fn info(
        &self,
        book_url: impl Into<String>,
        done: impl FnOnce(Result<Book>) + Send + 'static,
    ) -> Result<OperationHandle> {
        let book_url = book_url.into();
        self.spawn(move |source| source.info(&book_url), done)
    }

    pub fn toc(
        &self,
        book: Book,
        done: impl FnOnce(Result<Vec<Chapter>>) + Send + 'static,
    ) -> Result<OperationHandle> {
        self.spawn(move |source| source.toc(&book), done)
    }

    pub fn toc_outcome(
        &self,
        book: Book,
        done: impl FnOnce(Result<TocOutcome>) + Send + 'static,
    ) -> Result<OperationHandle> {
        self.spawn(move |source| source.toc_outcome(&book), done)
    }

    pub fn content(
        &self,
        book: Book,
        chapter: Chapter,
        done: impl FnOnce(Result<String>) + Send + 'static,
    ) -> Result<OperationHandle> {
        self.spawn(move |source| source.content(&book, &chapter), done)
    }

    pub fn content_outcome(
        &self,
        book: Book,
        chapter: Chapter,
        done: impl FnOnce(Result<ContentOutcome>) + Send + 'static,
    ) -> Result<OperationHandle> {
        self.spawn(move |source| source.content_outcome(&book, &chapter), done)
    }

    pub fn decode_cover_url(
        &self,
        cover_url: impl Into<String>,
        done: impl FnOnce(Result<String>) + Send + 'static,
    ) -> Result<OperationHandle> {
        let cover_url = cover_url.into();
        self.spawn(move |source| source.decode_cover_url(&cover_url), done)
    }

    pub fn fetch_bytes(
        &self,
        url: impl Into<String>,
        done: impl FnOnce(Result<FetchedBytes>) + Send + 'static,
    ) -> Result<OperationHandle> {
        let url = url.into();
        self.spawn(move |source| source.fetch_bytes(&url), done)
    }

    pub fn download_resources(
        &self,
        book: Book,
        done: impl FnOnce(Result<Vec<MediaResource>>) + Send + 'static,
    ) -> Result<OperationHandle> {
        self.spawn(move |source| source.download_resources(&book), done)
    }
}

/// A compiled RSS source that launches non-blocking typed operations on its
/// worker pool.
#[derive(Clone)]
pub struct RssSession {
    source: Arc<CompiledRssSource>,
}

impl RssSession {
    pub fn new(source: CompiledRssSource) -> Self {
        Self {
            source: Arc::new(source),
        }
    }

    pub fn compiled(&self) -> &CompiledRssSource {
        &self.source
    }

    pub fn spawn<T, F>(
        &self,
        operation: F,
        done: impl FnOnce(Result<T>) + Send + 'static,
    ) -> Result<OperationHandle>
    where
        T: Send + 'static,
        F: FnOnce(&CompiledRssSource) -> Result<T> + Send + 'static,
    {
        let source = self.source.clone();
        let workers = self.source.runtime.workers.clone();
        let cancel = CancelToken::new();
        let worker_cancel = cancel.clone();
        workers.spawn(move || {
            let _guard = crate::cancel::enter(worker_cancel.clone());
            let result = if worker_cancel.is_cancelled() {
                Err(Error::Cancelled)
            } else {
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| operation(&source)))
                    .unwrap_or_else(|_| {
                        Err(Error::Host("source operation worker panicked".to_string()))
                    })
            };
            done(result);
        })?;
        Ok(OperationHandle { cancel })
    }

    pub fn sort_entries(
        &self,
        done: impl FnOnce(Result<Vec<ExploreEntry>>) + Send + 'static,
    ) -> Result<OperationHandle> {
        self.spawn(|source| source.sort_entries(), done)
    }

    pub fn articles(
        &self,
        sort_name: impl Into<String>,
        sort_url: impl Into<String>,
        page: i32,
        key: Option<String>,
        done: impl FnOnce(Result<RssFeed>) + Send + 'static,
    ) -> Result<OperationHandle> {
        let sort_name = sort_name.into();
        let sort_url = sort_url.into();
        self.spawn(
            move |source| source.articles(&sort_name, &sort_url, page, key.as_deref()),
            done,
        )
    }

    pub fn articles_for_entry(
        &self,
        entry: ExploreEntry,
        page: i32,
        key: Option<String>,
        done: impl FnOnce(Result<RssFeed>) + Send + 'static,
    ) -> Result<OperationHandle> {
        self.spawn(
            move |source| source.articles_for_entry(&entry, page, key.as_deref()),
            done,
        )
    }

    pub fn content(
        &self,
        article: RssArticle,
        done: impl FnOnce(Result<String>) + Send + 'static,
    ) -> Result<OperationHandle> {
        self.spawn(move |source| source.content(&article), done)
    }

    pub fn decode_cover_url(
        &self,
        cover_url: impl Into<String>,
        done: impl FnOnce(Result<String>) + Send + 'static,
    ) -> Result<OperationHandle> {
        let cover_url = cover_url.into();
        self.spawn(move |source| source.decode_cover_url(&cover_url), done)
    }
}
