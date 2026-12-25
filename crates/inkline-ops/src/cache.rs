//! In-memory cache of opened books (invariant 3): at most a fixed number of archives stay
//! open at once, the least recently used one is closed first, and nothing is ever extracted
//! to disk.

use std::sync::Arc;

use inkline_core::book_id::BookId;

pub(crate) type SharedArchive =
    Arc<inkline_core::epub::EpubArchive<std::io::BufReader<std::fs::File>>>;

/// Opened archives, least recently used first.
pub(crate) struct ArchiveCache {
    capacity: usize,
    entries: Vec<(BookId, SharedArchive)>,
}

impl ArchiveCache {
    pub(crate) fn new(capacity: usize) -> Self {
        Self {
            capacity,
            entries: Vec::new(),
        }
    }

    /// The archive of a cached book, which becomes the most recently used one.
    pub(crate) fn get(&mut self, book_id: &BookId) -> Option<SharedArchive> {
        let index = self.entries.iter().position(|(id, _)| id == book_id)?;
        let (id, archive) = self.entries.remove(index);
        let shared = Arc::clone(&archive);
        self.entries.push((id, archive));
        Some(shared)
    }

    /// Caches an archive. A capacity of zero keeps nothing.
    pub(crate) fn insert(&mut self, book_id: BookId, archive: SharedArchive) {
        self.remove(&book_id);
        while self.entries.len() >= self.capacity && !self.entries.is_empty() {
            // Dropping the entry closes the file — unless a caller still holds the archive.
            self.entries.remove(0);
        }
        if self.capacity > 0 {
            self.entries.push((book_id, archive));
        }
    }

    /// Forgets a book without touching its file.
    pub(crate) fn remove(&mut self, book_id: &BookId) {
        self.entries.retain(|(id, _)| id != book_id);
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use inkline_core::epub::EpubArchive;
    use inkline_core::testutil::EpubBuilder;

    use super::*;

    /// An archive opened from a file of its own. The temporary directory is returned so that
    /// the caller can keep it alive for as long as the archive is open.
    fn archive(title: &str) -> (tempfile::TempDir, SharedArchive) {
        let dir = tempfile::tempdir().unwrap();
        let bytes = EpubBuilder::epub3()
            .title(title)
            .chapter("c1", "ch1.xhtml", "<p>a</p>")
            .build();
        let path = dir.path().join("book.epub");
        std::fs::write(&path, bytes).unwrap();
        (dir, Arc::new(EpubArchive::open(&path).unwrap()))
    }

    #[test]
    fn least_recently_used_archives_are_closed_first() {
        let mut cache = ArchiveCache::new(2);
        let (a, b, c, d) = (
            BookId::parse(&"a".repeat(64)).unwrap(),
            BookId::parse(&"b".repeat(64)).unwrap(),
            BookId::parse(&"c".repeat(64)).unwrap(),
            BookId::parse(&"d".repeat(64)).unwrap(),
        );
        assert!(cache.get(&a).is_none());
        // Every directory stays alive until the end of the test: the archives read from it.
        let mut dirs = Vec::new();
        let mut open = |title| {
            let (dir, archive) = archive(title);
            dirs.push(dir);
            archive
        };
        cache.insert(a.clone(), open("a"));
        cache.insert(b.clone(), open("b"));
        assert_eq!(cache.entries.len(), 2);

        // Reading `a` makes `b` the least recently used, so `c` displaces `b`.
        let hit = cache.get(&a).unwrap();
        assert_eq!(hit.package().metadata.title, "a");
        cache.insert(c.clone(), open("c"));
        assert_eq!(cache.entries.len(), 2);
        assert!(cache.get(&b).is_none(), "b should have been evicted");
        assert!(cache.get(&a).is_some() && cache.get(&c).is_some());

        // Inserting a book again replaces its entry.
        cache.insert(a.clone(), open("a again"));
        assert_eq!(cache.entries.len(), 2);
        assert_eq!(cache.get(&a).unwrap().package().metadata.title, "a again");
        assert_eq!(cache.get(&c).unwrap().package().metadata.title, "c");

        // `a` is now the least recently used, so `d` displaces it — and the archive handed
        // out earlier stays usable after its eviction.
        cache.insert(d, open("d"));
        assert!(cache.get(&a).is_none(), "a should have been evicted");
        assert!(cache.get(&c).is_some());
        assert_eq!(hit.package().metadata.title, "a");

        cache.remove(&c);
        assert!(cache.get(&c).is_none());
        assert_eq!(cache.entries.len(), 1);
        drop(dirs);
    }

    #[test]
    fn a_capacity_of_zero_keeps_nothing() {
        let mut cache = ArchiveCache::new(0);
        let (dir, opened) = archive("a");
        cache.insert(BookId::parse(&"a".repeat(64)).unwrap(), opened);
        assert!(cache.entries.is_empty());
        drop(dir);
    }
}
