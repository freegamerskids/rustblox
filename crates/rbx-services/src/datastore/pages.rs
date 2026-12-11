//! Page objects shared by the DataStore listings.

use crate::datastore::file::{SortedEntry, StoreInfo, VersionInfo};
use crate::error::ServiceError;

/// A deterministic page sequence with an opaque cursor per page.
#[derive(Debug, Clone, PartialEq)]
pub struct Pages<T> {
    pages: Vec<Vec<T>>,
    cursors: Vec<String>,
    index: usize,
}

impl<T> Pages<T> {
    /// Builds the pages. An empty sequence still has one finished empty page.
    pub fn new(pages: Vec<(Vec<T>, String)>) -> Self {
        let (pages, cursors) = if pages.is_empty() {
            (vec![Vec::new()], vec![String::new()])
        } else {
            pages.into_iter().unzip()
        };
        Self {
            pages,
            cursors,
            index: 0,
        }
    }

    /// Whether the current page is the last.
    pub fn is_finished(&self) -> bool {
        self.index + 1 >= self.pages.len()
    }

    /// The current page.
    pub fn current_page(&self) -> &[T] {
        &self.pages[self.index]
    }

    /// The opaque cursor of the current position.
    pub fn cursor(&self) -> &str {
        self.cursors
            .get(self.index)
            .map(String::as_str)
            .unwrap_or_default()
    }

    /// The zero-based page index.
    pub fn current_page_index(&self) -> usize {
        self.index
    }

    /// The number of pages including the current one.
    pub fn page_count(&self) -> usize {
        self.pages.len()
    }

    /// Advances to the next page, or raises the documented error when the
    /// sequence is already finished.
    pub fn advance_to_next_page(&mut self) -> Result<(), ServiceError> {
        if self.is_finished() {
            return Err(ServiceError::symbolic("N/A", "No pages to advance to."));
        }
        self.index += 1;
        Ok(())
    }
}

/// A page of ordered-store entries.
pub type DataStorePages = Pages<SortedEntry>;
/// A page of key names.
pub type DataStoreKeyPages = Pages<String>;
/// A page of version records.
pub type DataStoreVersionPages = Pages<VersionInfo>;
/// A page of data-store listings.
pub type DataStoreListingPages = Pages<StoreInfo>;
