// SPDX-License-Identifier: MPL-2.0
//! Bounded, per-session history of completed pages. The live page stays with
//! the caller, which owns input routing, rendering and completion semantics.
use std::collections::VecDeque;

/// Keep small caller-owned references alongside the text so eviction,
/// navigation and clearing never leave a separate index out of sync.
/// The byte budget covers text. The caller bounds the size of T.
pub struct PageHistory<T = ()> {
    pages: VecDeque<(Box<str>, T)>,
    max_pages: usize,
    max_bytes: usize,
    bytes: usize,
    cursor: Option<usize>,
}

impl PageHistory {
    pub fn new(max_pages: usize, max_bytes: usize) -> Self {
        Self::with_metadata(max_pages, max_bytes)
    }

    /// Append a text-only page.
    pub fn record(&mut self, page: String) -> bool {
        self.record_with(page, ())
    }
}

impl<T> PageHistory<T> {
    /// A zero limit disables retention. The byte limit counts UTF-8 text.
    pub fn with_metadata(max_pages: usize, max_bytes: usize) -> Self {
        Self {
            pages: VecDeque::new(),
            max_pages,
            max_bytes,
            bytes: 0,
            cursor: None,
        }
    }

    /// Append a completed page and return to live view. Empty or individually
    /// oversized pages are rejected without disturbing the current selection.
    pub fn record_with(&mut self, page: String, metadata: T) -> bool {
        if self.max_pages == 0 || page.is_empty() || page.len() > self.max_bytes {
            return false;
        }
        self.close();
        while self.pages.len() >= self.max_pages || self.bytes > self.max_bytes - page.len() {
            if let Some((old, _)) = self.pages.pop_front() {
                self.bytes -= old.len();
            }
        }
        self.bytes += page.len();
        self.pages.push_back((page.into_boxed_str(), metadata));
        true
    }

    /// Move from live view to the last retained page or toward older pages.
    /// Returns whether the selection changed.
    pub fn older(&mut self) -> bool {
        let Some(index) = self.cursor.unwrap_or(self.pages.len()).checked_sub(1) else {
            return false;
        };
        self.cursor = Some(index);
        true
    }

    /// Advancing past the newest retained page returns to live view.
    pub fn newer(&mut self) -> bool {
        let Some(index) = self.cursor else {
            return false;
        };
        self.cursor = (index + 1 < self.pages.len()).then_some(index + 1);
        true
    }

    pub fn close(&mut self) {
        self.cursor = None;
    }

    /// The reference attached to the selected page, or none in live view.
    pub fn selected_metadata(&self) -> Option<&T> {
        Some(&self.pages[self.cursor?].1)
    }

    /// Text and one-based position within the retained pages, or live view.
    pub fn selected(&self) -> Option<(&str, usize, usize)> {
        let index = self.cursor?;
        Some((&self.pages[index].0, index + 1, self.pages.len()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metadata_tracks_eviction_navigation_and_rejected_pages() {
        let mut h = PageHistory::with_metadata(3, 5);
        for (text, id) in [("aa", 1), ("bb", 2), ("cc", 3)] {
            assert!(h.record_with(text.to_owned(), id));
        }
        assert!(h.older());
        assert_eq!(h.selected_metadata(), Some(&3));
        assert!(!h.record_with("toolong".into(), 4));
        assert_eq!(h.selected_metadata(), Some(&3));
        assert!(h.older());
        assert_eq!(h.selected_metadata(), Some(&2));
        assert!(!h.older());
        assert!(h.newer() && h.newer());
        assert_eq!(h.selected_metadata(), None);
    }

    #[test]
    fn page_history_eviction_and_live_boundary() {
        let mut h = PageHistory::new(2, 7);
        assert!(!h.older());
        for page in ["A", "B", "C"] {
            assert!(h.record(page.into()));
        }
        assert!(h.older() && h.older() && !h.older());
        assert_eq!(h.selected(), Some(("B", 1, 2)));
        assert!(!h.record("过长了".into()));
        assert_eq!(h.selected(), Some(("B", 1, 2)));
        assert!(h.newer() && h.newer() && !h.newer());
        assert!(h.selected().is_none());
        assert!(h.record("一二".into()) && h.record("三".into()));
        assert!(h.older() && !h.older());
        assert_eq!(h.selected(), Some(("三", 1, 1)));
        h.close();
        assert!(h.selected().is_none());
    }
}
