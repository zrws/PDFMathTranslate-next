//! Persistent bounded reply cache and per-job request coalescing. Never put
//! provider URLs, command lines, credentials or original prompts in SQLite.
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    path::Path,
    sync::{Arc, Mutex, OnceLock},
};

use anyhow::Result;
use brayer::engine::{errors::EngineError, translator::TranslationCache};
use sha2::{Digest, Sha256};

use crate::files;

type CachedResult = Result<String, EngineError>;
type Flight = Arc<OnceLock<CachedResult>>;

// Cache lookups run synchronously on the calling worker. One client
// request can involve several segments, possibly using different keys.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Access {
    Untracked,
    Empty,
    Hit,
    Coalesced,
    Miss,
}
thread_local! {
    static ACCESS: Cell<Access> = const { Cell::new(Access::Untracked) };
    // Only the standalone provider pipe accepts an additional cache scope.
    // One worker handles this complete request (including all segments).
    static CLIENT_SCOPE: RefCell<Option<String>> = const { RefCell::new(None) };
}

pub(super) fn with_hit_status<T>(
    scope: Option<String>,
    request: impl FnOnce() -> T,
) -> (T, bool, bool) {
    let prior_scope = CLIENT_SCOPE.replace(scope);
    let previous = ACCESS.replace(Access::Empty);
    let result = request();
    let access = ACCESS.replace(previous);
    CLIENT_SCOPE.replace(prior_scope);
    (result, access == Access::Hit, access == Access::Coalesced)
}

pub(super) struct Cache {
    db: TranslationCache,
    pending: Mutex<HashMap<String, Flight>>,
}

impl Cache {
    pub fn new(home: &Path) -> Result<Self> {
        let db_path = home.join(".cache/pdf2zh/translations.v1.db");
        for suffix in ["", "-shm", "-wal", "-journal"] {
            files::owned(
                home,
                &db_path.with_file_name(format!("translations.v1.db{suffix}")),
            )?;
        }
        Ok(Self {
            db: TranslationCache::new(db_path),
            pending: Mutex::new(HashMap::new()),
        })
    }

    pub fn get_or_request(
        &self,
        key: String,
        cacheable: impl Fn(&str) -> bool,
        request: impl FnOnce() -> CachedResult,
    ) -> CachedResult {
        let key = CLIENT_SCOPE.with_borrow(|scope| match scope {
            Some(extra) => digest(&["provider-json-v1", &key, extra]),
            None => key,
        });
        // Register before checking SQLite to avoid a second network request
        // racing a cache fill. Only the owner performs the lookup and write.
        let entry = self
            .pending
            .lock()
            .unwrap()
            .entry(key.clone())
            .or_default()
            .clone();
        let mut current = Access::Coalesced;
        let result = entry.get_or_init(|| {
            let response = if let Ok(Some(text)) = self.db.get(&key)
                && cacheable(&text)
            {
                current = Access::Hit;
                Ok(text)
            } else {
                current = Access::Miss;
                let result = request();
                if let Ok(text) = &result
                    && cacheable(text)
                {
                    let _ = self.db.put(&key, text);
                }
                result
            };
            self.pending.lock().unwrap().remove(&key);
            response
        });
        // Preserve the Python cache counter: only the caller that read
        // SQLite gets a hit. Followers share its result without another
        // cache lookup. One real request makes a segmented call a miss.
        let previous = ACCESS.get();
        if !matches!(previous, Access::Untracked | Access::Miss) {
            ACCESS.set(if current == Access::Miss || result.is_err() {
                Access::Miss
            } else if previous == Access::Coalesced || current == Access::Coalesced {
                Access::Coalesced
            } else {
                Access::Hit
            });
        }
        // The last reader can transfer ownership of a large reply. Only
        // simultaneous readers of a coalesced request need actual copies.
        Arc::unwrap_or_clone(entry)
            .into_inner()
            .expect("completed cache lookup")
    }
}

/// Length prefixes keep different system/user boundaries unambiguous.
pub(super) fn digest(fields: &[&str]) -> String {
    let mut hash = Sha256::new();
    for field in fields {
        hash.update((field.len() as u64).to_be_bytes());
        hash.update(field.as_bytes());
    }
    format!("{:x}", hash.finalize())
}
