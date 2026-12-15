use std::{
    collections::{HashSet, VecDeque},
    fs::{File, Metadata},
    io::{self, Read},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use super::{
    DurableMemoryStatus, DurableMemoryType, LexicalIndex, MAX_MEMORY_QUERY_CHARS, MAX_QUERY_LIMIT,
    TemporalGranularity,
    lexical_bm25::{Bm25Corpus, ScoredPage, matches_trigger, tokenize},
};

const MAX_CACHED_PAGES: usize = 32;

#[derive(Debug)]
struct CachedPage {
    query: Box<str>,
    require_trigger: bool,
    groups: Vec<bool>,
    offset: usize,
    limit: usize,
    page: Arc<ScoredPage>,
}

#[derive(Debug)]
pub(super) struct PreparedLexicalIndex {
    pub index: LexicalIndex,
    corpus: Bm25Corpus,
    pages: Mutex<VecDeque<CachedPage>>,
}

impl PreparedLexicalIndex {
    fn new(index: LexicalIndex) -> Self {
        Self {
            corpus: Bm25Corpus::new(&index.items),
            index,
            pages: Mutex::default(),
        }
    }

    pub(super) async fn rank_page(
        self: &Arc<Self>,
        query: &str,
        offset: usize,
        limit: usize,
        includes: impl Fn(DurableMemoryType, DurableMemoryStatus, Option<TemporalGranularity>) -> bool,
    ) -> io::Result<Arc<ScoredPage>> {
        self.rank_inner(query, offset, limit, includes, None).await
    }

    pub(super) async fn rank_triggers(
        self: &Arc<Self>,
        query: &str,
        terms: &HashSet<String>,
    ) -> io::Result<Arc<ScoredPage>> {
        self.rank_inner(
            query,
            0,
            MAX_QUERY_LIMIT,
            |_, status, _| status == DurableMemoryStatus::Active,
            Some(terms),
        )
        .await
    }

    async fn rank_inner(
        self: &Arc<Self>,
        query: &str,
        offset: usize,
        limit: usize,
        includes: impl Fn(DurableMemoryType, DurableMemoryStatus, Option<TemporalGranularity>) -> bool,
        trigger_terms: Option<&HashSet<String>>,
    ) -> io::Result<Arc<ScoredPage>> {
        let groups = self.corpus.select_groups(includes);
        let cacheable = query.len() <= 4 * MAX_MEMORY_QUERY_CHARS && limit <= MAX_QUERY_LIMIT;
        if cacheable {
            let mut pages = self.pages.lock().expect("lexical page cache lock");
            if let Some(position) = pages.iter().position(|cached| {
                cached.query.as_ref() == query
                    && cached.require_trigger == trigger_terms.is_some()
                    && cached.groups == groups
                    && cached.offset == offset
                    && cached.limit == limit
            }) {
                let entry = pages.remove(position).expect("cached page exists");
                let page = Arc::clone(&entry.page);
                pages.push_back(entry);
                return Ok(page);
            }
        }

        let tokens = tokenize(query);
        if tokens.is_empty() {
            return Ok(Arc::new(ScoredPage::default()));
        }
        // Cold queries prepare eligible groups off the async runtime. Each group
        // shares its completed postings across all filters for this file version.
        let groups = if self.corpus.is_prepared(&groups) {
            groups
        } else {
            let index = Arc::clone(self);
            tokio::task::spawn_blocking(move || {
                index.corpus.prepare(&index.index.items, &groups);
                groups
            })
            .await
            .map_err(io::Error::other)?
        };
        let page = Arc::new(match trigger_terms {
            Some(terms) => self
                .corpus
                .rank_matching(&tokens, &groups, offset, limit, |i| {
                    matches_trigger(&self.index.items[i].keywords, terms)
                }),
            None => self.corpus.rank_page(&tokens, &groups, offset, limit),
        });
        if cacheable {
            let mut pages = self.pages.lock().expect("lexical page cache lock");
            if pages.len() == MAX_CACHED_PAGES {
                pages.pop_front();
            }
            pages.push_back(CachedPage {
                query: query.into(),
                require_trigger: trigger_terms.is_some(),
                groups,
                offset,
                limit,
                page: Arc::clone(&page),
            });
        }
        Ok(page)
    }
}

/// Process-local cache shared by a store's authorized views. The index remains
/// derived from the on-disk lexical file and every hit checks its identity.
#[derive(Debug, Default)]
pub(super) struct LexicalIndexCache {
    #[cfg(unix)]
    entries: Mutex<VecDeque<CachedIndex>>,
}

impl LexicalIndexCache {
    #[cfg(unix)]
    pub(super) fn current(&self, path: &Path) -> Option<Arc<PreparedLexicalIndex>> {
        self.find(path, &std::fs::metadata(path).ok()?)
    }

    #[cfg(not(unix))]
    pub(super) fn current(&self, _path: &Path) -> Option<Arc<PreparedLexicalIndex>> {
        // Without a stable file identity, reload through the opened file.
        None
    }

    pub(super) fn load(
        &self,
        path: PathBuf,
        validate: impl FnOnce(&LexicalIndex) -> io::Result<()>,
    ) -> io::Result<Option<Arc<PreparedLexicalIndex>>> {
        let opened = File::open(&path);
        #[cfg(unix)]
        if opened.is_err() {
            self.evict(&path);
        }
        let mut file = match opened {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let metadata = file.metadata()?;
        if let Some(cached) = self.find(&path, &metadata) {
            return Ok(Some(cached));
        }
        #[cfg(unix)]
        self.evict(&path);

        let mut raw = String::new();
        file.read_to_string(&mut raw)?;
        if raw.trim().is_empty() {
            return Ok(None);
        }
        let index: LexicalIndex = serde_json::from_str(raw.trim()).map_err(|error| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("failed to deserialize json: {error}"),
            )
        })?;
        validate(&index)?;
        let index = Arc::new(PreparedLexicalIndex::new(index));
        #[cfg(unix)]
        self.remember(path, file, &metadata, &index);
        Ok(Some(index))
    }

    #[cfg(not(unix))]
    fn find(&self, _path: &Path, _metadata: &Metadata) -> Option<Arc<PreparedLexicalIndex>> {
        None
    }

    #[cfg(unix)]
    fn find(&self, path: &Path, metadata: &Metadata) -> Option<Arc<PreparedLexicalIndex>> {
        let version = FileVersion::from(metadata);
        let mut entries = self.entries.lock().expect("lexical index cache lock");
        let position = entries
            .iter()
            .position(|entry| entry.path == path && entry.version == version)?;
        let entry = entries.remove(position).expect("cached index exists");
        let index = Arc::clone(&entry.index);
        entries.push_back(entry);
        Some(index)
    }

    #[cfg(unix)]
    fn evict(&self, path: &Path) {
        let mut entries = self.entries.lock().expect("lexical index cache lock");
        let removed = entries
            .iter()
            .position(|entry| entry.path == path)
            .and_then(|position| entries.remove(position));
        drop(entries);
        drop(removed);
    }

    #[cfg(unix)]
    fn remember(
        &self,
        path: PathBuf,
        file: File,
        metadata: &Metadata,
        index: &Arc<PreparedLexicalIndex>,
    ) {
        const MAX_INDEXES: usize = 8;
        const MAX_INDEX_BYTES: u64 = 64 * 1024 * 1024;
        let version = FileVersion::from(metadata);
        if !metadata.is_file()
            || version.bytes > MAX_INDEX_BYTES
            || file.metadata().ok().as_ref().map(FileVersion::from) != Some(version)
        {
            return;
        }
        let mut entries = self.entries.lock().expect("lexical index cache lock");
        let mut bytes = entries.iter().map(|entry| entry.version.bytes).sum::<u64>();
        while entries.len() == MAX_INDEXES || bytes + version.bytes > MAX_INDEX_BYTES {
            let evicted = entries.pop_front().expect("cached index to evict");
            bytes -= evicted.version.bytes;
        }
        entries.push_back(CachedIndex {
            path,
            version,
            index: Arc::clone(index),
            // Keep the inode alive so reuse cannot make a replacement look identical.
            _file: file,
        });
    }
}

#[cfg(unix)]
#[derive(Debug)]
struct CachedIndex {
    path: PathBuf,
    version: FileVersion,
    index: Arc<PreparedLexicalIndex>,
    _file: File,
}

#[cfg(unix)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FileVersion {
    device: u64,
    inode: u64,
    bytes: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}

#[cfg(unix)]
impl From<&Metadata> for FileVersion {
    fn from(metadata: &Metadata) -> Self {
        use std::os::unix::fs::MetadataExt;
        Self {
            device: metadata.dev(),
            inode: metadata.ino(),
            bytes: metadata.len(),
            modified: (metadata.mtime(), metadata.mtime_nsec()),
            changed: (metadata.ctime(), metadata.ctime_nsec()),
        }
    }
}
