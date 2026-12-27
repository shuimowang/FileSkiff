mod coverage;
mod smart;
mod spans;
use super::{Filters, Kind, Request, ordinal_upper};
use crate::files::Entry;
use crate::i18n::t;
use rusqlite::{Connection, OpenFlags, OptionalExtension, Transaction, params, params_from_iter};
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

const SCHEMA_VERSION: i64 = 1;
const APPLICATION_ID: i64 = 0x5159_5249;
const HIDDEN: u32 = 0x02;
const SYSTEM: u32 = 0x04;
const REPARSE_POINT: u32 = 0x400;
type Result<T> = std::result::Result<T, String>;

const SCHEMA: &str = "
    CREATE TABLE roots (
        key TEXT PRIMARY KEY,
        generation INTEGER NOT NULL DEFAULT 0,
        checkpoint TEXT
    ) WITHOUT ROWID;
    CREATE TABLE dirs (
        id INTEGER PRIMARY KEY,
        root TEXT NOT NULL REFERENCES roots(key) ON DELETE CASCADE,
        key TEXT NOT NULL,
        path TEXT NOT NULL,
        generation INTEGER NOT NULL,
        signature BLOB,
        n INTEGER NOT NULL DEFAULT 0,
        UNIQUE(root, key)
    );
    CREATE INDEX dirs_generation ON dirs(root, generation);
    CREATE TABLE items (
        id INTEGER PRIMARY KEY,
        dir INTEGER NOT NULL REFERENCES dirs(id) ON DELETE CASCADE,
        name TEXT NOT NULL,
        extension TEXT NOT NULL,
        folder INTEGER NOT NULL,
        size INTEGER,
        modified INTEGER,
        attributes INTEGER NOT NULL,
        UNIQUE(dir, name)
    );
    CREATE INDEX items_extension ON items(extension, folder);
    CREATE INDEX items_kind ON items(folder);
    CREATE TABLE stats (
        id INTEGER PRIMARY KEY CHECK(id = 1),
        count INTEGER NOT NULL,
        version INTEGER NOT NULL
    );
    INSERT INTO stats VALUES(1, 0, 0);
    CREATE VIRTUAL TABLE postings USING fts5(
        tokens, content='', contentless_delete=1,
        tokenize='trigram case_sensitive 1'
    );
    CREATE TRIGGER postings_delete AFTER DELETE ON items BEGIN
        DELETE FROM postings WHERE rowid = old.id;
    END;
    CREATE TRIGGER directory_count AFTER UPDATE OF n ON dirs WHEN new.n <> old.n BEGIN
        UPDATE stats SET count = count + new.n - old.n WHERE id = 1;
    END;
    CREATE TRIGGER directory_delete AFTER DELETE ON dirs WHEN old.n <> 0 BEGIN
        UPDATE stats SET count = count - old.n WHERE id = 1;
    END;
";

// Keep the spelling index separate. Existing name postings stay readable
// during the one-time upgrade, including in already running windows.
const SPELLING_SCHEMA: &str = "
    CREATE VIRTUAL TABLE IF NOT EXISTS phonetics USING fts5(
        tokens, content='', contentless_delete=1,
        tokenize='trigram case_sensitive 1'
    );
    CREATE TABLE IF NOT EXISTS spelling_progress (
        id INTEGER PRIMARY KEY CHECK(id=1), cursor INTEGER NOT NULL, last INTEGER NOT NULL
    );
    INSERT OR IGNORE INTO spelling_progress VALUES(1,0,coalesce((SELECT max(id) FROM items),0));
    CREATE TABLE IF NOT EXISTS spelling_pending (id INTEGER PRIMARY KEY);
    CREATE TRIGGER IF NOT EXISTS spelling_insert AFTER INSERT ON items
       WHEN length(CAST(new.name AS BLOB)) <> length(new.name) BEGIN
        INSERT OR IGNORE INTO spelling_pending(id) VALUES(new.id);
    END;
    CREATE TRIGGER IF NOT EXISTS spelling_remove AFTER DELETE ON items
       WHEN length(CAST(old.name AS BLOB)) <> length(old.name) BEGIN
        DELETE FROM phonetics WHERE rowid=old.id;
        DELETE FROM spelling_pending WHERE id=old.id;
    END;
";

fn spell(db: &Connection, id: i64, name: &str, folder: bool) -> Result<bool> {
    if name.is_ascii() {
        return Ok(false);
    }
    let base = if folder {
        name
    } else {
        name.rsplit_once('.')
            .filter(|(stem, _)| !stem.is_empty())
            .map_or(name, |(stem, _)| stem)
    };
    let Some((full, initials)) = super::phonetic::keys(base) else {
        return Ok(false);
    };
    let packed = pack_tokens(&full) + "\u{2}" + &pack_tokens(&initials);
    db.prepare_cached("INSERT OR REPLACE INTO phonetics(rowid,tokens) VALUES(?,?)")
        .and_then(|mut s| s.execute(params![id, packed]))
        .map_err(db_error)?;
    Ok(true)
}

fn flush_spellings(db: &Connection, limit: i64) -> Result<usize> {
    let mut stmt=db.prepare_cached(
        "SELECT i.id,i.name,i.folder FROM spelling_pending q CROSS JOIN items i ON i.id=q.id LIMIT ?"
    ).map_err(db_error)?;
    let rows = stmt
        .query_map([limit], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, bool>(2)?,
            ))
        })
        .map_err(db_error)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(db_error)?;
    let mut remove = db
        .prepare_cached("DELETE FROM spelling_pending WHERE id=?")
        .map_err(db_error)?;
    for (id, name, folder) in &rows {
        spell(db, *id, name, *folder)?;
        remove.execute([id]).map_err(db_error)?;
    }
    Ok(rows.len())
}

fn has_spelling(db: &Connection) -> Result<bool> {
    db.prepare_cached("SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='spelling_progress')")
        .and_then(|mut stmt| stmt.query_row([], |row| row.get(0)))
        .map_err(db_error)
}
impl Store {
    pub(super) fn has_pinyin(&self) -> Result<bool> {
        has_spelling(&self.connection)
    }

    // Filename matches and fuzzy fallback both run on the original postings.
    // Only a pinyin search can opt this profile into a second index.
    pub(super) fn enable_pinyin(&mut self) -> Result<()> {
        if self.has_pinyin()? {
            return Ok(());
        }
        let tx = self
            .connection
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(db_error)?;
        tx.execute_batch(SPELLING_SCHEMA).map_err(db_error)?;
        spans::bump(&tx)?;
        tx.commit().map_err(db_error)
    }
    pub(super) fn spellings_pending(&self) -> Result<bool> {
        self.connection.query_row("SELECT cursor<last OR EXISTS(SELECT 1 FROM spelling_pending) FROM spelling_progress WHERE id=1",[],|r|r.get(0)).map_err(db_error)
    }

    /// Resume from a stable rowid watermark, never reopening any user file.
    /// Work is interleaved with change notifications rather than blocking startup.
    pub(super) fn advance_spellings(&mut self) -> Result<bool> {
        let tx = self.connection.transaction().map_err(db_error)?;
        let (cursor, last): (i64, i64) = tx
            .query_row(
                "SELECT cursor,last FROM spelling_progress WHERE id=1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(db_error)?;
        let mut changed = flush_spellings(&tx, 2048)? > 0;
        if cursor < last {
            let mut next = cursor;
            let mut n = 0;
            {
                let mut scan=tx.prepare_cached("SELECT id,name,folder FROM items WHERE id>? AND id<=? ORDER BY id LIMIT 8192").map_err(db_error)?;
                let mut rows = scan.query(params![cursor, last]).map_err(db_error)?;
                while let Some(row) = rows.next().map_err(db_error)? {
                    next = row.get(0).map_err(db_error)?;
                    let raw = row.get_ref(1).map_err(db_error)?;
                    if let Ok(name) = raw.as_str()
                        && !name.is_ascii()
                    {
                        changed |= spell(&tx, next, name, row.get(2).map_err(db_error)?)?;
                    }
                    n += 1;
                }
            }
            if n < 8192 {
                next = last;
            }
            tx.execute("UPDATE spelling_progress SET cursor=? WHERE id=1", [next])
                .map_err(db_error)?;
            changed |= next == last;
        }
        if changed {
            spans::bump(&tx)?;
        }
        tx.commit().map_err(db_error)?;
        self.spellings_pending()
    }
}

pub(crate) struct DirSnapshot {
    pub dir: PathBuf,
    pub entries: Vec<Entry>,
}

pub(crate) struct FileChange {
    pub path: PathBuf,
    pub entry: Option<Entry>,
}

pub(crate) struct SearchPage {
    pub(super) matches: smart::Matches,
    pub(super) can_suggest: bool,
    pub items: Vec<Entry>,
    pub has_more: bool,
    pub count: Option<u64>,
    pub scope_covered: bool,
}

pub(crate) struct Store {
    connection: Connection,
}

impl Store {
    fn from_connection(db: Connection) -> Result<Self> {
        use rusqlite::functions::FunctionFlags;
        // SQLite's built-in NOCASE folds ASCII only. Share the exact matcher
        // used for local directories and cache the bound patterns per query.
        db.create_scalar_function(
            "fileskiff_suffix",
            2,
            FunctionFlags::SQLITE_UTF8
                | FunctionFlags::SQLITE_DETERMINISTIC
                | FunctionFlags::SQLITE_DIRECTONLY,
            |context| {
                let suffixes = context.get_or_create_aux(1, |group| {
                    group
                        .as_str()
                        .map(|all| all.split('|').map(str::to_owned).collect::<Vec<_>>())
                })?;
                Ok(context
                    .get_raw(0)
                    .as_str()
                    .is_ok_and(|name| crate::picker::suffix_matches(name, &suffixes)))
            },
        )
        .map_err(db_error)?;
        Ok(Self { connection: db })
    }
    pub(crate) fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent).map_err(|e| {
                crate::i18n::fmt!(
                    "无法创建本机索引目录：{e}",
                    "Could not create the local index folder: {e}"; e
                )
            })?;
        }
        let mut db = Connection::open(path).map_err(db_error)?;
        db.busy_timeout(Duration::from_secs(5)).map_err(db_error)?;
        let identity = database_identity(&db).map_err(db_error)?;
        if identity != (0, 0) && identity != (APPLICATION_ID, SCHEMA_VERSION) {
            return Err(t(
                "此文件不是当前 Rust 本机索引。",
                "This file is not a FileSkiff index.",
            )
            .into());
        }
        if identity == (0, 0) {
            let objects: i64 = db
                .query_row("SELECT count(*) FROM sqlite_schema", [], |r| r.get(0))
                .map_err(db_error)?;
            if objects != 0 {
                return Err(t(
                    "此文件已由其他数据库使用。",
                    "The file is already in use by another database.",
                )
                .into());
            }
        }
        db.execute_batch(
            "PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;
             PRAGMA foreign_keys=ON; PRAGMA temp_store=MEMORY; PRAGMA cache_size=-16000;",
        )
        .map_err(db_error)?;
        if identity == (0, 0) {
            let transaction = db
                .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
                .map_err(db_error)?;
            let live = database_identity(&transaction).map_err(db_error)?;
            if live == (0, 0) {
                transaction.execute_batch(SCHEMA).map_err(db_error)?;
                transaction
                    .pragma_update(None, "application_id", APPLICATION_ID)
                    .map_err(db_error)?;
                transaction
                    .pragma_update(None, "user_version", SCHEMA_VERSION)
                    .map_err(db_error)?;
            } else if live != (APPLICATION_ID, SCHEMA_VERSION) {
                return Err(t(
                    "此文件已由其他数据库使用。",
                    "The file is already in use by another database.",
                )
                .into());
            }
            transaction.commit().map_err(db_error)?;
        }
        coverage::install(&mut db)?;
        spans::install(&mut db)?;
        Self::from_connection(db)
    }

    pub(crate) fn reader(path: &Path) -> Result<Self> {
        let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(db_error)?;
        db.busy_timeout(Duration::from_secs(5)).map_err(db_error)?;
        if database_identity(&db).map_err(db_error)? != (APPLICATION_ID, SCHEMA_VERSION) {
            return Err(t(
                "本机索引尚未初始化或版本不兼容。",
                "The local index is not ready or uses an incompatible format.",
            )
            .into());
        }
        db.execute_batch(
            "PRAGMA query_only=ON; PRAGMA temp_store=MEMORY; PRAGMA cache_size=-8000;",
        )
        .map_err(db_error)?;
        Self::from_connection(db)
    }

    pub(crate) fn progress(&self) -> Result<(u64, u64)> {
        self.connection
            .query_row("SELECT count,version FROM stats WHERE id=1", [], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .map_err(db_error)
    }

    #[cfg(test)]
    pub(crate) fn indexed_count(&self) -> Result<u64> {
        self.progress().map(|(count, _)| count)
    }

    #[cfg(test)]
    pub(crate) fn has_root(&self, root: &Path) -> Result<bool> {
        self.connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM roots WHERE key=?)",
                [key_for(root)?],
                |row| row.get(0),
            )
            .map_err(db_error)
    }

    pub(crate) fn roots(&self) -> Result<Vec<PathBuf>> {
        let mut statement = self
            .connection
            .prepare_cached("SELECT key FROM roots ORDER BY key")
            .map_err(db_error)?;
        let rows = statement
            .query_map([], |row| row.get::<_, String>(0).map(PathBuf::from))
            .map_err(db_error)?;
        rows.collect::<rusqlite::Result<Vec<_>>>().map_err(db_error)
    }

    pub(crate) fn contains_directory(&self, root: &Path, dir: &Path) -> Result<bool> {
        self.connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM dirs WHERE root=? AND key=?)",
                params![key_for(root)?, key_for(dir)?],
                |row| row.get(0),
            )
            .map_err(db_error)
    }

    // A deletion may be reported via an 8.3 alias, or an item may already
    // have disappeared before its initial create notification was drained.
    // Confirm only exact names incrementally; otherwise re-list the parent.
    pub(super) fn contains_item(&self, root: &Path, path: &Path) -> Result<bool> {
        let (Some(parent), Some(name)) = (path.parent(), path.file_name().and_then(|s| s.to_str()))
        else {
            return Ok(false);
        };
        let (root, parent) = (key_for(root)?, key_for(parent)?);
        self.connection
            .prepare_cached(
                "SELECT EXISTS(SELECT 1 FROM dirs d JOIN items i ON i.dir=d.id
                 WHERE d.root=? AND d.key=? AND i.name=?)",
            )
            .and_then(|mut q| q.query_row(params![root, parent, name], |r| r.get(0)))
            .map_err(db_error)
    }

    pub(crate) fn checkpoint(&self, root: &Path) -> Result<Option<String>> {
        self.connection
            .query_row(
                "SELECT checkpoint FROM roots WHERE key=?",
                [key_for(root)?],
                |r| r.get::<_, Option<String>>(0),
            )
            .optional()
            .map(|value| value.flatten())
            .map_err(db_error)
    }

    pub(crate) fn set_checkpoint(&mut self, root: &Path, value: Option<&str>) -> Result<()> {
        self.connection
            .execute(
                "UPDATE roots SET checkpoint=? WHERE key=?",
                params![value, key_for(root)?],
            )
            .map_err(db_error)?;
        Ok(())
    }

    pub(crate) fn begin_scan(&mut self, root: &Path) -> Result<i64> {
        let root = key_for(root)?;
        let transaction = self.connection.transaction().map_err(db_error)?;
        let generation = transaction
            .query_row(
                "INSERT INTO roots(key,generation) VALUES(?1, 1)
             ON CONFLICT(key) DO UPDATE SET generation=roots.generation+1,checkpoint=NULL
             RETURNING generation",
                [&root],
                |rou| rou.get(0),
            )
            .map_err(db_error)?;
        // A stopped full scan leaves its last complete rows searchable. Clearing the
        // cursor here makes the next writer reconcile again before it can use USN.
        transaction.commit().map_err(db_error)?;
        Ok(generation)
    }

    pub(crate) fn apply_snapshots(
        &mut self,
        root: &Path,
        generation: i64,
        snapshots: &[DirSnapshot],
    ) -> Result<bool> {
        self.apply(root, generation, snapshots, &[])
    }

    pub(crate) fn reconcile(
        &mut self,
        root: &Path,
        snapshots: &[DirSnapshot],
        changes: &[FileChange],
    ) -> Result<bool> {
        self.apply(root, 0, snapshots, changes)
    }

    fn apply(
        &mut self,
        root: &Path,
        generation: i64,
        snapshots: &[DirSnapshot],
        changes: &[FileChange],
    ) -> Result<bool> {
        if snapshots.is_empty() && changes.is_empty() {
            return Ok(false);
        }
        let root = key_for(root)?;
        let transaction = self.connection.transaction().map_err(db_error)?;
        let generation = current_generation(&transaction, &root, generation)?;
        let mut added = spans::Insertions::default();
        let mut changed = false;
        for snapshot in snapshots {
            changed |= put_directory(&transaction, &root, generation, snapshot, &mut added)?;
        }
        for change in changes {
            changed |= apply_file_change(&transaction, &root, change, &mut added)?;
        }
        added.merge(&transaction, &root)?;
        finish_write(transaction, changed)
    }

    pub(crate) fn finish_scan(&mut self, root: &Path, generation: i64) -> Result<bool> {
        let root = key_for(root)?;
        let transaction = self.connection.transaction().map_err(db_error)?;
        if generation <= 0 {
            return Err(t(
                "这一轮索引核对没有有效的代数。",
                "The current index scan has an invalid generation number.",
            )
            .into());
        }
        current_generation(&transaction, &root, generation)?;
        let changed = transaction
            .execute(
                "DELETE FROM dirs WHERE root=? AND generation<>?",
                params![root, generation],
            )
            .map_err(db_error)?
            != 0;
        finish_write(transaction, changed)
    }

    // A temporarily locked directory is still present. Carry forward its
    // previous snapshots through this sweep, without claiming a fresh listing.
    pub(super) fn retain_branch(&mut self, root: &Path, dir: &Path, generation: i64) -> Result<()> {
        if generation <= 0 {
            return Ok(());
        }
        let root = key_for(root)?;
        let key = key_for(dir)?;
        validate_scope(&root, &key)?;
        let (prefix, limit) = subtree_bounds(&key);
        let tx = self.connection.transaction().map_err(db_error)?;
        current_generation(&tx, &root, generation)?;
        // Keep both lookups on (root,key), even for a very large root.
        tx.execute(
            "UPDATE dirs SET generation=?1 WHERE root=?2 AND key=?3 AND generation<>?1",
            params![generation, root, key],
        )
        .map_err(db_error)?;
        tx.execute(
            "UPDATE dirs SET generation=?1 WHERE root=?2 AND key>=?3 AND key<?4 AND generation<>?1",
            params![generation, root, prefix, limit],
        )
        .map_err(db_error)?;
        tx.commit().map_err(db_error)
    }

    pub(crate) fn purge_descendants(&mut self, root: &Path, dir: &Path) -> Result<bool> {
        let root = key_for(root)?;
        let dir = key_for(dir)?;
        let transaction = self.connection.transaction().map_err(db_error)?;
        let changed = delete_subtree(&transaction, &root, &dir)?;
        finish_write(transaction, changed)
    }

    pub(crate) fn drop_root(&mut self, root: &Path) -> Result<bool> {
        let root = key_for(root)?;
        let transaction = self.connection.transaction().map_err(db_error)?;
        let changed = transaction
            .execute("DELETE FROM roots WHERE key=?", [&root])
            .map_err(db_error)?
            != 0;
        finish_write(transaction, changed)
    }

    #[cfg(test)]
    fn search(
        &self,
        query: &str,
        offset: usize,
        limit: usize,
        show_hidden: bool,
        show_protected: bool,
        include_count: bool,
    ) -> Result<SearchPage> {
        self.search_request(
            &Request {
                query: query.into(),
                offset,
                show_hidden,
                show_protected,
                include_count,
                ..Default::default()
            },
            limit,
        )
    }

    pub(super) fn search_while(
        &self,
        request: &Request,
        limit: usize,
        cancelled: std::sync::Arc<std::sync::atomic::AtomicBool>,
    ) -> Result<SearchPage> {
        use std::sync::atomic::Ordering;
        if cancelled.load(Ordering::Acquire) {
            return Err(String::new());
        }
        self.connection
            .progress_handler(4000, Some(move || cancelled.load(Ordering::Acquire)));
        let result = self.search_request(request, limit);
        self.connection.progress_handler(0, None::<fn() -> bool>);
        result
    }

    pub(super) fn search_request(&self, request: &Request, limit: usize) -> Result<SearchPage> {
        let empty = |scope_covered| SearchPage {
            can_suggest: false,
            matches: Default::default(),
            items: Vec::new(),
            has_more: false,
            count: request.include_count.then_some(0),
            scope_covered,
        };
        let page_size = limit.min(2_000);
        let offset = i64::try_from(request.offset).unwrap_or(i64::MAX);
        let terms = SearchTerms::parse(request.query.trim(), &request.filters)?;
        let transaction = self.connection.unchecked_transaction().map_err(db_error)?;
        let scope = if let Some(folder) = &request.scope {
            let Some(bounds) = SearchScope::lookup(&transaction, folder)? else {
                return Ok(empty(false));
            };
            // An explicit directory is already on a single drive. Intersect
            // here so the subtree query can retain its narrower index plan.
            let drives = &request.filters.drives;
            if !drives.is_empty()
                && !drives.iter().any(|drive| {
                    bounds
                        .root
                        .strip_prefix(drive.as_str())
                        .is_some_and(|s| s.starts_with('\\'))
                })
            {
                return Ok(empty(true));
            }
            Some(bounds)
        } else {
            None
        };
        let Some(terms) = terms else {
            return Ok(empty(true));
        };
        let single = terms.words.len() == 1 && !request.query.contains('"');
        if request.match_mode == super::MatchMode::Pinyin
            && single
            && smart::pinyin_eligible(&terms.words[0])
        {
            let page = smart::pinyin_page(&transaction, terms, request, page_size, scope)?;
            transaction.commit().map_err(db_error)?;
            return Ok(page);
        }
        let eligible = request.match_mode == super::MatchMode::Literal
            && single
            && smart::fuzzy_eligible(&terms.words[0])
            && offset == 0;
        let word = (eligible && request.fuzzy_fallback).then(|| ordinal_upper(&terms.words[0]));
        let mut plan = SearchPlan::new(terms, request, scope);
        plan.narrow_drives(&transaction, request)?;
        let mut page = smart::fetch_page(&transaction, &plan, request, page_size + 1)?;
        // A file may have appeared while the UI waited for typing to stop.
        // Recheck the literal query in the same snapshot before widening it.
        let can_suggest = eligible && page.is_empty() && !request.fuzzy_fallback;
        if page.is_empty()
            && let Some(word) = word
        {
            let fallback = smart::fuzzy_page(&transaction, &plan, &word, request, page_size)?;
            transaction.commit().map_err(db_error)?;
            return Ok(fallback);
        }
        let has_more = page.len() > page_size;
        if has_more {
            page.pop();
        }
        let count = if request.include_count {
            Some(if !has_more && (offset == 0 || !page.is_empty()) {
                offset as u64 + page.len() as u64
            } else {
                smart::count(&transaction, &plan)? as u64
            })
        } else {
            None
        };
        transaction.commit().map_err(db_error)?;
        Ok(SearchPage {
            can_suggest,
            matches: Default::default(),
            items: page,
            has_more,
            count,
            scope_covered: true,
        })
    }
}

fn db_error(error: rusqlite::Error) -> String {
    crate::i18n::fmt!("本机索引数据库：{error}", "Local index database: {error}"; error)
}

fn database_identity(db: &Connection) -> rusqlite::Result<(i64, i64)> {
    Ok((
        db.pragma_query_value(None, "application_id", |row| row.get(0))?,
        db.pragma_query_value(None, "user_version", |row| row.get(0))?,
    ))
}

fn finish_write(transaction: Transaction<'_>, changed: bool) -> Result<bool> {
    if changed {
        if has_spelling(&transaction)? {
            flush_spellings(&transaction, 5000)?;
        }
        spans::bump(&transaction)?;
    }
    transaction.commit().map_err(db_error)?;
    Ok(changed)
}

fn current_generation(db: &Connection, root: &str, expected: i64) -> Result<i64> {
    let current = db
        .query_row("SELECT generation FROM roots WHERE key=?", [root], |row| {
            row.get(0)
        })
        .optional()
        .map_err(db_error)?
        .ok_or(t(
            "索引范围还未创建。",
            "The indexing scope has not been created yet.",
        ))?;
    if expected != 0 && current != expected {
        return Err(t(
            "这轮索引核对已由新一轮替换。",
            "A newer scan has replaced this index scan.",
        )
        .into());
    }
    Ok(current)
}

fn display_path(path: &Path) -> Result<String> {
    let path = path
        .to_str()
        .ok_or(t(
            "索引路径无法表示为 Unicode。",
            "The index path cannot be represented as Unicode.",
        ))?
        .replace('/', "\\");
    let stripped = if let Some(suffix) = path.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{suffix}")
    } else {
        path.strip_prefix(r"\\?\").unwrap_or(&path).to_owned()
    };
    Ok(if stripped.len() > 3 {
        stripped.trim_end_matches('\\').to_owned()
    } else {
        stripped
    })
}

fn key_for(path: &Path) -> Result<String> {
    display_path(path).map(|value| ordinal_upper(&value))
}

fn child_path(parent: &str, child: &str) -> String {
    if parent.ends_with('\\') {
        format!("{parent}{child}")
    } else {
        format!(r"{parent}\{child}")
    }
}

fn within(root: &str, path: &str) -> bool {
    path == root
        || path
            .strip_prefix(root)
            .is_some_and(|suffix| root.ends_with('\\') || suffix.starts_with('\\'))
}

fn validate_scope(root: &str, path: &str) -> Result<()> {
    if within(root, path) {
        Ok(())
    } else {
        Err(t(
            "索引更新路径超出选定范围。",
            "The path to update is outside the indexing scope.",
        )
        .into())
    }
}

// SQLite BINARY keys. ']' immediately follows '\' in UTF-8, so the half-open
// interval includes descendants only. No LIKE wildcards or sibling prefixes.
fn subtree_bounds(key: &str) -> (String, String) {
    let prefix = if key.ends_with('\\') {
        key.to_owned()
    } else {
        format!(r"{key}\")
    };
    let limit = format!("{}]", &prefix[..prefix.len() - 1]);
    (prefix, limit)
}

fn delete_subtree(db: &Connection, root: &str, key: &str) -> Result<bool> {
    validate_scope(root, key)?;
    let (prefix, limit) = subtree_bounds(key);
    // An OR can make SQLite scan every folder in this root for each miss.
    // These are two narrow seeks in the caller's existing transaction.
    let listed = db
        .prepare_cached("DELETE FROM dirs WHERE root=?1 AND key=?2")
        .and_then(|mut s| s.execute(params![root, key]))
        .map_err(db_error)?;
    let children = db
        .prepare_cached("DELETE FROM dirs WHERE root=?1 AND key>=?2 AND key<?3")
        .and_then(|mut s| s.execute(params![root, prefix, limit]))
        .map_err(db_error)?;
    Ok(listed != 0 || children != 0)
}

#[derive(PartialEq, Eq)]
struct Metadata {
    folder: bool,
    size: Option<u64>,
    modified: Option<i64>,
    attributes: u32,
}

impl Metadata {
    fn from_entry(entry: &Entry) -> Self {
        Self {
            folder: entry.is_dir,
            size: if entry.is_dir { None } else { entry.size },
            modified: entry.modified,
            attributes: entry.attributes,
        }
    }

    fn row(row: &rusqlite::Row<'_>, start: usize) -> rusqlite::Result<Self> {
        Ok(Self {
            folder: row.get(start)?,
            size: row.get(start + 1)?,
            modified: row.get(start + 2)?,
            attributes: row.get(start + 3)?,
        })
    }

    fn regular_directory(&self) -> bool {
        self.folder && self.attributes & REPARSE_POINT == 0
    }
}

fn snapshot_signature(snapshot: &[Entry]) -> [u8; 32] {
    let mut hash = Sha256::new();
    for entry in snapshot {
        let meta = Metadata::from_entry(entry);
        hash.update((entry.name.len() as u64).to_le_bytes());
        hash.update(entry.name.as_bytes());
        hash.update([
            u8::from(meta.folder),
            u8::from(meta.size.is_some()),
            u8::from(meta.modified.is_some()),
        ]);
        hash.update(meta.size.unwrap_or_default().to_le_bytes());
        hash.update(meta.modified.unwrap_or_default().to_le_bytes());
        hash.update(meta.attributes.to_le_bytes());
    }
    hash.finalize().into()
}

fn extension(name: &str, is_dir: bool) -> String {
    if is_dir {
        return String::new();
    }
    name.rsplit_once('.')
        .map_or(String::new(), |(_, ext)| ordinal_upper(ext))
}

fn update_metadata(
    db: &Connection,
    id: i64,
    name: &str,
    old: &Metadata,
    new: &Metadata,
) -> Result<()> {
    let rows = if old.folder == new.folder {
        // A change to length, time or attributes does not change secondary indexes.
        db.prepare_cached("UPDATE items SET size=?,modified=?,attributes=? WHERE id=?")
            .and_then(|mut s| s.execute(params![new.size, new.modified, new.attributes, id]))
    } else {
        db.prepare_cached(
            "UPDATE items SET extension=?,folder=?,size=?,modified=?,attributes=? WHERE id=?",
        )
        .and_then(|mut s| {
            s.execute(params![
                extension(name, new.folder),
                new.folder,
                new.size,
                new.modified,
                new.attributes,
                id
            ])
        })
    };
    rows.map(|_| ()).map_err(db_error)
}

fn put_directory(
    db: &Connection,
    root: &str,
    generation: i64,
    snapshot: &DirSnapshot,
    added: &mut spans::Insertions,
) -> Result<bool> {
    let path = display_path(&snapshot.dir)?;
    let key = ordinal_upper(&path);
    validate_scope(root, &key)?;
    let signature = snapshot_signature(&snapshot.entries);
    let existing = db
        .prepare_cached("SELECT id, path, generation, signature FROM dirs WHERE root=? AND key=?")
        .and_then(|mut s| {
            s.query_row(params![root, key], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, Option<Vec<u8>>>(3)?,
                ))
            })
            .optional()
        })
        .map_err(db_error)?;
    if let Some((id, old_path, old_gen, old_sig)) = &existing
        && old_sig.as_deref() == Some(signature.as_slice())
    {
        if old_path != &path || old_gen != &generation {
            db.prepare_cached("UPDATE dirs SET path=?, generation=? WHERE id=?")
                .and_then(|mut s| s.execute(params![path, generation, id]))
                .map_err(db_error)?;
        }
        return Ok(old_path != &path);
    }
    let mut previous = HashMap::new();
    let (dir, mut changed) = match existing {
        Some((id, old_path, _, _)) => {
            let mut statement = db
                .prepare_cached(
                    "SELECT id,name,folder,size,modified,attributes FROM items WHERE dir=?",
                )
                .map_err(db_error)?;
            let rows = statement
                .query_map([id], |row| {
                    Ok((
                        row.get::<_, String>(1)?,
                        (row.get::<_, i64>(0)?, Metadata::row(row, 2)?),
                    ))
                })
                .map_err(db_error)?;
            for row in rows {
                let (name, info) = row.map_err(db_error)?;
                previous.insert(name, info);
            }
            (id, old_path != path)
        }
        None => {
            db.prepare_cached("INSERT INTO dirs(root,key,path,generation) VALUES(?,?,?,?)")
                .and_then(|mut s| s.execute(params![root, key, path, generation]))
                .map_err(db_error)?;
            (db.last_insert_rowid(), false)
        }
    };

    // The same physical directory can get a new case spelling. Keep the
    // descendant catalog when the authoritative listing still has that name.
    let kept_folders: HashSet<_> = if previous.values().any(|(_, item)| item.regular_directory()) {
        snapshot
            .entries
            .iter()
            .filter(|entry| entry.is_dir && entry.attributes & REPARSE_POINT == 0)
            .map(|entry| ordinal_upper(&entry.name))
            .collect()
    } else {
        HashSet::new()
    };
    let mut used = HashSet::with_capacity(snapshot.entries.len());
    let mut insert = db.prepare_cached("INSERT INTO items(dir,name,extension,folder,size,modified,attributes) VALUES(?,?,?,?,?,?,?)")
        .map_err(db_error)?;
    let mut tokenize = db
        .prepare_cached("INSERT INTO postings(rowid,tokens) VALUES(?,?)")
        .map_err(db_error)?;
    for entry in &snapshot.entries {
        if !used.insert(entry.name.as_str()) {
            continue;
        }
        let current = Metadata::from_entry(entry);
        if let Some((id, old)) = previous.remove(&entry.name) {
            if old != current {
                if old.regular_directory() && !current.regular_directory() {
                    delete_subtree(db, root, &child_path(&key, &ordinal_upper(&entry.name)))?;
                }
                update_metadata(db, id, &entry.name, &old, &current)?;
                changed = true;
            }
        } else {
            insert
                .execute(params![
                    dir,
                    entry.name,
                    extension(&entry.name, current.folder),
                    current.folder,
                    current.size,
                    current.modified,
                    current.attributes
                ])
                .map_err(db_error)?;
            let id = db.last_insert_rowid();
            added.add(id);
            tokenize
                .execute(params![id, pack_tokens(&entry.name)])
                .map_err(db_error)?;
            changed = true;
        }
    }
    let mut remove = db
        .prepare_cached("DELETE FROM items WHERE id=?")
        .map_err(db_error)?;
    for (name, (id, old)) in previous {
        if old.regular_directory() {
            let folded = ordinal_upper(&name);
            if !kept_folders.contains(&folded) {
                delete_subtree(db, root, &child_path(&key, &folded))?;
            }
        }
        remove.execute([id]).map_err(db_error)?;
        changed = true;
    }
    db.prepare_cached("UPDATE dirs SET path=?,generation=?,signature=?,n=? WHERE id=?")
        .and_then(|mut s| {
            s.execute(params![
                path,
                generation,
                signature.as_slice(),
                used.len() as i64,
                dir
            ])
        })
        .map_err(db_error)?;
    Ok(changed)
}

fn apply_file_change(
    db: &Connection,
    root: &str,
    change: &FileChange,
    added: &mut spans::Insertions,
) -> Result<bool> {
    let key = key_for(&change.path)?;
    validate_scope(root, &key)?;
    let parent = change
        .path
        .parent()
        .ok_or(t("文件缺少所在目录。", "The file has no parent folder."))?;
    let name = change.path.file_name().and_then(|n| n.to_str()).ok_or(t(
        "文件名无法表示为 Unicode。",
        "The file name cannot be represented as Unicode.",
    ))?;
    if change
        .entry
        .as_ref()
        .is_some_and(|entry| entry.name != name)
    {
        return Err(t(
            "增量文件名与路径不一致，请刷新目录。",
            "The file name no longer matches its path. Refresh the folder.",
        )
        .into());
    }
    let parent_key = key_for(parent)?;
    validate_scope(root, &parent_key)?;
    let dir = db
        .prepare_cached("SELECT id FROM dirs WHERE root=? AND key=?")
        .and_then(|mut statement| {
            statement
                .query_row(params![root, parent_key], |r| r.get::<_, i64>(0))
                .optional()
        })
        .map_err(db_error)?;
    let Some(dir) = dir else {
        if change.entry.is_none() {
            return Ok(false);
        }
        return Err(t(
            "该文件的所在目录还没有索引快照。",
            "The parent folder has not been indexed yet.",
        )
        .into());
    };

    let previous = db
        .prepare_cached(
            "SELECT id,folder,size,modified,attributes FROM items WHERE dir=? AND name=?",
        )
        .and_then(|mut s| {
            s.query_row(params![dir, name], |row| {
                Ok((row.get::<_, i64>(0)?, Metadata::row(row, 1)?))
            })
            .optional()
        })
        .map_err(db_error)?;
    if change.entry.is_none() && previous.is_none() {
        // The Windows watcher may report a deletion by its old 8.3 alias.
        // Exact-name lookup is insufficient to establish absence in this case.
        return Err(t(
            "无法核对删除记录，请刷新所在目录。",
            "Could not verify the deletion. Refresh the parent folder.",
        )
        .into());
    }
    let current = change.entry.as_ref().map(Metadata::from_entry);
    if previous.as_ref().map(|(_, data)| data) == current.as_ref() {
        return Ok(false);
    }

    if previous
        .as_ref()
        .is_some_and(|(_, old)| old.regular_directory())
        && !current.as_ref().is_some_and(Metadata::regular_directory)
    {
        delete_subtree(db, root, &key)?;
    }
    let delta = match (previous, current) {
        (Some((id, old)), Some(info)) => {
            update_metadata(db, id, name, &old, &info)?;
            0
        }
        (None, Some(info)) => {
            db.prepare_cached("INSERT INTO items(dir,name,extension,folder,size,modified,attributes) VALUES(?,?,?,?,?,?,?)")
                .and_then(|mut s|s.execute(params![dir,name,extension(name,info.folder),info.folder,info.size,info.modified,info.attributes]))
                .map_err(db_error)?;
            let id = db.last_insert_rowid();
            added.add(id);
            db.prepare_cached("INSERT INTO postings(rowid,tokens) VALUES(?,?)")
                .and_then(|mut s| s.execute(params![id, pack_tokens(name)]))
                .map_err(db_error)?;
            1
        }
        (Some((id, _)), None) => {
            db.prepare_cached("DELETE FROM items WHERE id=?")
                .and_then(|mut s| s.execute([id]))
                .map_err(db_error)?;
            -1
        }
        (None, None) => return Ok(false),
    };
    // The next directory reconciliation must not reuse a signature from before
    // this exact update, especially for hard links and missed live events.
    db.prepare_cached("UPDATE dirs SET signature=NULL,n=n+? WHERE id=?")
        .and_then(|mut s| s.execute(params![delta, dir]))
        .map_err(db_error)?;
    Ok(true)
}

// Windows filenames cannot contain this separator. Bracketing each Unicode
// scalar lets both a single character and a two-character CJK term span FTS5
// trigrams; a longer quoted phrase still matches one continuous substring.
fn pack_tokens(text: &str) -> String {
    let mut packed = String::with_capacity(text.len() * 2 + 1);
    packed.push('\u{1}');
    if text.is_ascii() {
        for byte in text.bytes() {
            packed.push(char::from(byte.to_ascii_uppercase()));
            packed.push('\u{1}');
        }
    } else {
        for c in ordinal_upper(text).chars() {
            packed.push(c);
            packed.push('\u{1}');
        }
    }
    packed
}

#[derive(Clone)]
struct SearchScope {
    root: String,
    folder: String,
}

impl SearchScope {
    fn lookup(db: &Connection, path: &Path) -> Result<Option<Self>> {
        if !path.is_absolute()
            || path
                .components()
                .any(|p| p == std::path::Component::ParentDir)
        {
            return Ok(None);
        }
        let folder = key_for(path)?;
        // The same read transaction serves coverage, hits and count. An
        // excluded/offline folder must never degrade to an all-drives query.
        let root = db
            .prepare_cached(
                "SELECT r.key FROM roots r CROSS JOIN dirs d
                 ON d.root=r.key AND d.key=? LIMIT 1",
            )
            .and_then(|mut q| q.query_row([&folder], |row| row.get::<_, String>(0)))
            .optional()
            .map_err(db_error)?;
        Ok(root.map(|root| Self { root, folder }))
    }
}

#[derive(Default, Clone)]
struct SizeRange {
    min: Option<i64>,
    max: Option<i64>,
}

impl SizeRange {
    // Decimal input is converted with integer arithmetic. Floor and ceiling
    // differ for fractional bytes, so a comparison never rounds across a file.
    fn intersect(&mut self, value: &str) -> Option<()> {
        let op = [">=", "<=", ">", "<", "="]
            .into_iter()
            .find(|op| value.starts_with(op))
            .unwrap_or("");
        let value = &value[op.len()..];
        let (number, unit) = value.split_at(
            value
                .find(|c: char| c.is_ascii_alphabetic())
                .unwrap_or(value.len()),
        );
        let bytes = match unit.to_ascii_lowercase().as_str() {
            "" | "b" => 1u128,
            "k" | "kb" | "kib" => 1 << 10,
            "m" | "mb" | "mib" => 1 << 20,
            "g" | "gb" | "gib" => 1 << 30,
            "t" | "tb" | "tib" => 1 << 40,
            _ => return None,
        };
        let (whole, fract) = number.split_once('.').unwrap_or((number, ""));
        if whole.len() > 19
            || fract.len() > 9
            || number.ends_with('.')
            || !whole
                .bytes()
                .chain(fract.bytes())
                .all(|b| b.is_ascii_digit())
        {
            return None;
        }
        let base = whole.parse::<u128>().ok()? * bytes;
        let divisor = 10u128.pow(fract.len() as u32);
        let tail = if fract.is_empty() {
            0
        } else {
            fract.parse::<u128>().ok()? * bytes
        };
        let floor = i64::try_from(base + tail / divisor).ok()?;
        let ceil = floor.checked_add(i64::from(tail % divisor != 0))?;
        if !op.starts_with('<') {
            let low = if op == ">" {
                floor.checked_add(1)?
            } else {
                ceil
            };
            self.min = Some(low.max(self.min.unwrap_or(0)));
        }
        if !op.starts_with('>') {
            let high = if op == "<" { ceil - 1 } else { floor };
            self.max = Some(high.min(self.max.unwrap_or(i64::MAX)));
        }
        Some(())
    }
}

#[derive(Default, Clone)]
struct SearchTerms {
    words: Vec<String>,
    extensions: BTreeSet<String>,
    folder: Option<bool>,
    size: Option<SizeRange>,
    impossible: bool,
}

impl SearchTerms {
    fn parse(text: &str, filters: &Filters) -> Result<Option<Self>> {
        if (text.is_empty() && *filters == Filters::default())
            || text.len() > 16_384
            || text.encode_utf16().count() > 4096
            || text.contains('\0')
            || text.contains('\u{1}')
        {
            return Ok(None);
        }
        let mut result = Self::default();
        let mut part = String::new();
        let mut quoted = false;
        for c in text.chars() {
            if c == '"' {
                quoted = !quoted;
            } else if !quoted && c.is_whitespace() {
                if !part.is_empty() {
                    result.add(&part)?;
                    part.clear();
                }
            } else {
                part.push(c);
            }
        }
        if !part.is_empty() {
            result.add(&part)?;
        }
        if result.size.is_some() && result.folder == Some(true) {
            return Err(t(
                "大小筛选仅适用于文件，请选择「文件」或「全部」。",
                "Size filters apply to files. Choose Files or All.",
            )
            .into());
        }
        let empty = result.words.is_empty()
            && result.extensions.is_empty()
            && result.folder.is_none()
            && result.size.is_none();
        if result.impossible
            || (empty && !text.is_empty())
            || result.words.len() > 128
            || result.extensions.len() > 256
        {
            return Ok(None);
        }
        Ok(result.intersect(filters).then_some(result))
    }

    // Options narrow the complete typed query. In particular, an empty
    // intersection of two non-empty extension sets must never mean "all".
    fn intersect(&mut self, filters: &Filters) -> bool {
        if let Some(kind) = &filters.kind {
            let folder = *kind == Kind::Folder;
            if self.folder.is_some_and(|typed| typed != folder) {
                return false;
            }
            self.folder = Some(folder);
        }
        if !filters.extensions.is_empty() {
            let allowed: BTreeSet<_> = filters.extensions.iter().cloned().collect();
            if self.extensions.is_empty() {
                self.extensions = allowed;
            } else {
                self.extensions.retain(|ext| allowed.contains(ext));
                if self.extensions.is_empty() {
                    return false;
                }
            }
        }
        // SQLite INTEGER is signed. A minimum above its range cannot
        // match; a larger maximum includes every representable file size.
        if let Some(min) = filters.min_bytes {
            let Ok(min) = i64::try_from(min) else {
                return false;
            };
            let range = self.size.get_or_insert_default();
            range.min = Some(min.max(range.min.unwrap_or(0)));
        }
        if let Some(max) = filters.max_bytes {
            let max = i64::try_from(max).unwrap_or(i64::MAX);
            let range = self.size.get_or_insert_default();
            range.max = Some(max.min(range.max.unwrap_or(i64::MAX)));
        }
        if self.folder == Some(true) && (self.size.is_some() || !self.extensions.is_empty()) {
            return false;
        }
        if self
            .size
            .as_ref()
            .is_some_and(|s| s.min.unwrap_or(0) > s.max.unwrap_or(i64::MAX))
        {
            return false;
        }
        !matches!((filters.modified_from, filters.modified_before), (Some(a), Some(b)) if a >= b)
    }

    fn add(&mut self, part: &str) -> Result<()> {
        let (folder, value) = if part
            .get(..5)
            .is_some_and(|p| p.eq_ignore_ascii_case("file:"))
        {
            (Some(false), &part[5..])
        } else if part
            .get(..7)
            .is_some_and(|p| p.eq_ignore_ascii_case("folder:"))
        {
            (Some(true), &part[7..])
        } else {
            (None, part)
        };
        if let Some(folder) = folder {
            self.impossible |= self.folder.is_some_and(|previous| previous != folder);
            self.folder = Some(folder);
        }

        if value
            .get(..5)
            .is_some_and(|p| p.eq_ignore_ascii_case("size:"))
        {
            self.size
                .get_or_insert_default()
                .intersect(&value[5..])
                .ok_or_else(|| {
                    t(
                        "大小格式有误。试试 size:>10mb 或 size:<=1.5gb。",
                        "Invalid size. Try size:>10mb or size:<=1.5gb.",
                    )
                    .to_owned()
                })?;
            return Ok(());
        }
        let ext = if value
            .get(..4)
            .is_some_and(|p| p.eq_ignore_ascii_case("ext:"))
        {
            Some(&value[4..])
        } else {
            value.strip_prefix("*.").filter(|rest| !rest.contains('*'))
        };
        if let Some(ext) = ext {
            for item in ext.split([';', ',', '|']) {
                let item = item.trim().trim_start_matches('.');
                if !item.is_empty() {
                    self.extensions.insert(ordinal_upper(item));
                }
            }
        } else if !value.is_empty() {
            self.words.push(value.to_owned());
        }
        Ok(())
    }
}

#[derive(Clone)]
struct SearchPlan {
    table: &'static str,
    id: &'static str,
    filter: String,
    arguments: Vec<rusqlite::types::Value>,
}

impl SearchPlan {
    fn narrow_drives(&mut self, db: &Connection, request: &Request) -> Result<()> {
        if request.scope.is_some() || request.filters.drives.is_empty() {
            return Ok(());
        }
        if self.id == "i.id" && (request.order.is_some() || request.include_count) {
            return Ok(());
        }
        if let Some((first, last)) = spans::lookup(db, &request.filters.drives)? {
            // Root matching remains mandatory even when all recently inserted
            // rows appear contiguous. Rows on another drive can be interleaved.
            if self.id == "i.id" {
                self.table = "items i CROSS JOIN dirs s ON s.id=i.dir";
            }
            self.filter
                .push_str(&format!(" AND {} BETWEEN ? AND ?", self.id));
            self.arguments.extend([first.into(), last.into()]);
        }
        Ok(())
    }
    // Both the ordinary and phonetic posting paths must supply the directory
    // alias when a root predicate is present. Subtrees use a narrower plan.
    fn uses_root(request: &Request, scope: Option<&SearchScope>) -> bool {
        scope.map_or(!request.filters.drives.is_empty(), |s| s.root == s.folder)
    }

    fn new(terms: SearchTerms, request: &Request, scope: Option<SearchScope>) -> Self {
        let options = &request.filters;
        let has_words = !terms.words.is_empty();
        let by_root = Self::uses_root(request, scope.as_ref());
        let by_drive = by_root && scope.is_none();
        let metadata_filter = !request.show_hidden
            || !request.show_protected
            || terms.folder.is_some()
            || !terms.extensions.is_empty()
            || !options.file_suffixes.is_empty()
            || terms.size.is_some()
            || options.modified_from.is_some()
            || options.modified_before.is_some()
            || scope.is_some();
        let mut filters = Vec::new();
        let mut arguments = Vec::new();
        // On a subtree metadata search the (dir, name) index limits work to
        // that tree. Without statistics SQLite otherwise prefers scanning the
        // global kind or extension index. Unary + disqualifies only those two
        // predicates from index selection; both compare like-typed values.
        let prefix =
            if !has_words && (by_drive || scope.as_ref().is_some_and(|s| s.root != s.folder)) {
                "+"
            } else {
                ""
            };
        // Quote each literal inside a bound FTS expression. The posted tokens
        // contain the filename only, with the same ordinal folding as search.
        let phrase = |word: &String| format!("\"{}\"", pack_tokens(word).replace('"', "\"\""));
        let excluded = options
            .exclude_words
            .iter()
            .map(phrase)
            .collect::<Vec<_>>()
            .join(" OR ");
        if has_words {
            filters.push("postings MATCH ?".to_owned());
            let mut match_query = terms
                .words
                .iter()
                .map(phrase)
                .collect::<Vec<_>>()
                .join(" AND ");
            if !excluded.is_empty() {
                match_query = format!("({match_query}) NOT ({excluded})");
            }
            arguments.push(match_query.into());
        } else if !excluded.is_empty() {
            // FTS5 NOT needs a positive operand. With metadata-only filters
            // subtract the excluded rowids before either LIMIT or COUNT.
            filters.push("i.id NOT IN (SELECT rowid FROM postings WHERE postings MATCH ?)".into());
            arguments.push(excluded.into());
        }
        if !terms.extensions.is_empty() {
            filters.push(format!(
                "{prefix}i.extension IN ({})",
                vec!["?"; terms.extensions.len()].join(",")
            ));
            filters.push(format!("{prefix}i.folder=0"));
            arguments.extend(
                terms
                    .extensions
                    .into_iter()
                    .map(rusqlite::types::Value::Text),
            );
        }
        if !options.file_suffixes.is_empty() {
            filters.push("i.folder=0 AND fileskiff_suffix(i.name,?)".into());
            arguments.push(options.file_suffixes.join("|").into());
        }
        if let Some(folder) = terms.folder {
            filters.push(format!("{prefix}i.folder=?"));
            arguments.push(i64::from(folder).into());
        }
        if let Some(size) = terms.size {
            // Directories always have NULL size, which excludes them from
            // either comparison without an additional global kind scan.
            if let Some(min) = size.min {
                filters.push("i.size>=?".into());
                arguments.push(min.into());
            }
            if let Some(max) = size.max {
                filters.push("i.size<=?".into());
                arguments.push(max.into());
            }
        }
        // Both directory scans and journal replay store Unix milliseconds.
        if let Some(from) = options.modified_from {
            filters.push("i.modified>=?".into());
            arguments.push(from.into());
        }
        if let Some(before) = options.modified_before {
            filters.push("i.modified<?".into());
            arguments.push(before.into());
        }
        if !request.show_hidden {
            filters.push(format!("(i.attributes & {HIDDEN})=0"));
        } else if !request.show_protected {
            let both = HIDDEN | SYSTEM;
            filters.push(format!("(i.attributes & {both})<>{both}"));
        }
        let table = if has_words && by_root {
            "postings CROSS JOIN items i ON i.id=postings.rowid CROSS JOIN dirs s ON s.id=i.dir"
        } else if has_words && metadata_filter {
            "postings CROSS JOIN items i ON i.id=postings.rowid"
        } else if has_words {
            "postings"
        } else if by_drive {
            "dirs s CROSS JOIN items i ON i.dir=s.id"
        } else if by_root {
            "items i CROSS JOIN dirs s ON s.id=i.dir"
        } else {
            "items i"
        };
        if by_drive {
            // Test drive prefixes only in the tiny roots table, never on
            // individual paths. This covers multiple roots on one volume
            // without confusing UNC shares with drive letters. Name searches
            // start at FTS hits; metadata-only queries start at selected
            // roots and use dirs(root, ...) and items(dir, ...) indexes.
            filters.push(format!(
                "s.root IN (SELECT key FROM roots WHERE substr(key,1,3) IN ({}))",
                vec!["?"; options.drives.len()].join(",")
            ));
            arguments.extend(
                options
                    .drives
                    .iter()
                    .map(|d| rusqlite::types::Value::Text(format!(r"{d}\"))),
            );
        } else if let Some(SearchScope { root, folder }) = scope {
            if root == folder {
                // Drive roots can contain millions of items. Test the owning
                // directory per hit, without materializing the entire drive.
                filters.push("s.root=?".into());
                arguments.push(root.into());
            } else {
                let (start, end) = subtree_bounds(&folder);
                filters.push(
                    "i.dir IN (SELECT id FROM dirs WHERE root=? AND key=? UNION ALL
                     SELECT id FROM dirs WHERE root=? AND key>=? AND key<?)"
                        .into(),
                );
                arguments.extend(
                    [root.clone(), folder, root, start, end].map(rusqlite::types::Value::Text),
                );
            }
        }
        Self {
            table,
            id: if has_words { "postings.rowid" } else { "i.id" },
            filter: format!(" WHERE {}", filters.join(" AND ")),
            arguments,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn catalog() -> Store {
        let mut connection = Connection::open_in_memory().unwrap();
        connection.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
        connection.execute_batch(SCHEMA).unwrap();
        spans::install(&mut connection).unwrap();
        let mut db = Store::from_connection(connection).unwrap();
        db.enable_pinyin().unwrap();
        db
    }

    fn entry(parent: &str, name: &str, attributes: u32) -> Entry {
        let is_dir = attributes & 16 != 0;
        Entry {
            name: name.into(),
            path: child_path(parent, name),
            is_dir,
            size: (!is_dir).then_some(14),
            modified: Some(2),
            extension: String::new(),
            attributes,
        }
    }

    fn snapshot(dir: &str, entries: Vec<Entry>) -> DirSnapshot {
        DirSnapshot {
            dir: PathBuf::from(dir),
            entries,
        }
    }

    fn add_volume(db: &mut Store, root: &str, rows: Vec<Entry>) {
        let path = Path::new(root);
        let generation = db.begin_scan(path).unwrap();
        db.apply_snapshots(path, generation, &[snapshot(root, rows)])
            .unwrap();
        db.finish_scan(path, generation).unwrap();
    }

    #[test]
    fn coverage_upgrades_old_store_and_signals_only_visible_changes() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("files.db");
        let root = Path::new(r"C:\");
        {
            let old = Connection::open(&path).unwrap();
            old.execute_batch(SCHEMA).unwrap();
            old.pragma_update(None, "application_id", APPLICATION_ID)
                .unwrap();
            old.pragma_update(None, "user_version", SCHEMA_VERSION)
                .unwrap();
            let mut db = Store { connection: old };
            add_volume(&mut db, r"C:\", vec![entry(r"C:\", "kept.txt", 0)]);
            db.set_checkpoint(root, Some("journal")).unwrap();
        }
        let reader = Store::reader(&path).unwrap();
        assert_eq!(reader.read_coverage(root).unwrap(), None);
        assert_eq!(reader.coverage_stamp().unwrap(), 0);
        let mut db = Store::open(&path).unwrap();
        let progress = db.progress().unwrap();
        assert_eq!(progress.0, 1);
        assert_eq!(db.checkpoint(root).unwrap().as_deref(), Some("journal"));
        db.write_coverage(root, "first").unwrap();
        let first = reader.coverage_stamp().unwrap();
        assert!(first > 0);
        assert_eq!(
            reader.read_coverage(root).unwrap().as_deref(),
            Some("first")
        );
        db.write_coverage(root, "first").unwrap();
        assert_eq!(reader.coverage_stamp().unwrap(), first);
        db.write_coverage(root, "next").unwrap();
        let next = reader.coverage_stamp().unwrap();
        assert!(next > first);
        assert_eq!(db.progress().unwrap(), progress);
        drop(db);
        let mut db = Store::open(&path).unwrap();
        assert_eq!(db.read_coverage(root).unwrap().as_deref(), Some("next"));
        db.begin_scan(root).unwrap();
        assert_eq!(reader.read_coverage(root).unwrap(), None);
        assert!(reader.coverage_stamp().unwrap() > next);
        db.write_coverage(root, "another").unwrap();
        let last = reader.coverage_stamp().unwrap();
        db.drop_root(root).unwrap();
        assert!(reader.coverage_stamp().unwrap() > last);
        db.begin_scan(root).unwrap();
        assert_eq!(reader.read_coverage(root).unwrap(), None);
    }

    #[test]
    fn coverage_gaps_check_scope_unicode_reparse_and_cancellation() {
        let mut db = catalog();
        let scope = r"D:\demo";
        let root = Path::new(scope);
        let stop = std::sync::atomic::AtomicBool::new(false);
        let generation = db.begin_scan(root).unwrap();
        let snapshots = [
            snapshot(
                scope,
                vec![
                    entry(scope, "文档", 16),
                    entry(scope, "Über", 16),
                    entry(scope, "link", 16 | REPARSE_POINT),
                    entry(scope, "file", 0),
                ],
            ),
            snapshot(r"D:\demo\文档", vec![entry(r"D:\demo\文档", "丢失", 16)]),
            snapshot(r"D:\demo\ÜBER", vec![]),
        ];
        db.apply_snapshots(root, generation, &snapshots).unwrap();
        add_volume(&mut db, r"E:\", vec![entry(r"E:\", "unrelated", 16)]);
        assert_eq!(
            db.missing_directories(root, &stop).unwrap(),
            vec![PathBuf::from(r"D:\demo\文档\丢失")]
        );
        assert_eq!(
            db.missing_directories(Path::new(r"E:\"), &stop).unwrap(),
            vec![PathBuf::from(r"E:\unrelated")]
        );
        assert!(
            db.missing_directories(root, &std::sync::atomic::AtomicBool::new(true))
                .is_err()
        );
        db.connection
            .execute("UPDATE items SET name='..' WHERE name='丢失'", [])
            .unwrap();
        assert!(db.missing_directories(root, &stop).is_err());
        db.connection
            .execute("UPDATE items SET name='sub' WHERE name='..'", [])
            .unwrap();
        db.connection
            .execute(
                r"UPDATE dirs SET path='D:\demo2',key='D:\DEMO2' WHERE path='D:\demo\文档'",
                [],
            )
            .unwrap();
        assert!(db.missing_directories(root, &stop).is_err());
    }

    #[test]
    fn retain_busy_branch_scopes_the_generation_and_allows_later_refresh() {
        let mut db = catalog();
        let root = Path::new(r"C:\");
        let busy = Path::new(r"C:\busy");
        let child = Path::new(r"C:\busy\data");
        let sibling = Path::new(r"C:\busy2");
        let old = db.begin_scan(root).unwrap();
        let view = || {
            snapshot(
                r"C:\",
                vec![entry(r"C:\", "busy", 16), entry(r"C:\", "busy2", 16)],
            )
        };
        db.apply_snapshots(
            root,
            old,
            &[
                snapshot(r"C:\busy", vec![entry(r"C:\busy", "data", 16)]),
                snapshot(r"C:\busy\data", vec![entry(r"C:\busy\data", "a.txt", 0)]),
                snapshot(r"C:\busy2", vec![]),
                view(),
            ],
        )
        .unwrap();
        let generation = db.begin_scan(root).unwrap();
        db.apply_snapshots(root, generation, &[view()]).unwrap();
        assert!(db.retain_branch(root, busy, old).is_err());
        assert!(
            db.retain_branch(root, Path::new(r"D:\busy"), generation)
                .is_err()
        );
        db.retain_branch(root, sibling, 0).unwrap();
        db.retain_branch(root, busy, generation).unwrap();
        db.finish_scan(root, generation).unwrap();
        assert!(db.contains_directory(root, busy).unwrap());
        assert!(db.contains_directory(root, child).unwrap());
        assert!(!db.contains_directory(root, sibling).unwrap());
        assert!(db.contains_item(root, &child.join("a.txt")).unwrap());
        db.reconcile(root, &[snapshot(r"C:\busy\data", vec![])], &[])
            .unwrap();
        assert!(!db.contains_item(root, &child.join("a.txt")).unwrap());
    }

    #[test]
    fn drive_filter_intersects_criteria_before_sorting_counting_and_paging() {
        let mut db = catalog();
        for (base, file) in [
            (r"C:\", "report-00.pdf"),
            (r"\\server\d$\share", "report-01.pdf"),
            (r"D:\one", "report-05.pdf"),
            (r"d:\two\root", "report-04.pdf"),
            (r"E:\", "report-03.pdf"),
        ] {
            add_volume(
                &mut db,
                base,
                vec![
                    entry(base, file, 0),
                    entry(base, "report-06.pdf", HIDDEN),
                    entry(base, "report-draft.pdf", 0),
                    entry(base, "report-10.txt", 0),
                    entry(base, "report-dir", 16),
                ],
            );
        }
        let mut req: Request = serde_json::from_value(json!({
            "query":"report","includeCount":true,"order":"name",
            "filters":{"drives":["E:", "d:", "D:"], "extensions":["PDF"],"excludeWords":["draft"],
                       "minBytes":14,"maxBytes":14,"modifiedFrom":2,"modifiedBefore":3}
        }))
        .unwrap();
        assert_eq!(req.filters.drives, ["D:", "E:"]);
        let first = db.search_request(&req, 2).unwrap();
        assert_eq!(first.count, Some(3));
        assert!(first.has_more);
        assert_eq!(first.items[0].name, "report-03.pdf");
        assert_eq!(first.items[1].name, "report-04.pdf");
        req.offset = 2;
        let second = db.search_request(&req, 2).unwrap();
        assert_eq!(second.count, Some(3));
        assert!(!second.has_more);
        assert_eq!(second.items.len(), 1);
        assert_eq!(second.items[0].name, "report-05.pdf");

        req.offset = 0;
        req.query.clear();
        assert_eq!(db.search_request(&req, 2).unwrap().count, Some(3));
        req.filters = Filters {
            drives: vec!["D:".into()],
            ..Default::default()
        };
        assert_eq!(db.search_request(&req, 2).unwrap().count, Some(8));
        req.scope = Some(r"d:\ONE".into());
        assert_eq!(db.search_request(&req, 2).unwrap().count, Some(4));
        req.scope = Some(r"C:\".into());
        assert_eq!(db.search_request(&req, 2).unwrap().count, Some(0));
        req.scope = None;
        req.query = "report".into();
        req.show_hidden = true;
        req.show_protected = true;
        assert_eq!(db.search_request(&req, 2).unwrap().count, Some(10));
        req.filters.drives = vec!["Z:".into()];
        assert_eq!(db.search_request(&req, 2).unwrap().count, Some(0));
        req.filters.drives.clear();
        assert_eq!(db.search_request(&req, 2).unwrap().count, Some(25));
    }

    #[test]
    fn drive_filter_limits_phonetics_and_fuzzy_candidates() {
        let mut db = catalog();
        add_volume(
            &mut db,
            r"C:\",
            vec![
                entry(r"C:\", "合同.pdf", 0),
                entry(r"C:\", "bandzip.exe", 0),
                entry(r"C:\", "bandizip.exe", 0),
            ],
        );
        add_volume(
            &mut db,
            r"D:\project",
            vec![
                entry(r"D:\project", "合同.pdf", 0),
                entry(r"D:\project", "Bandizip.exe", 0),
            ],
        );
        let mut req: Request = serde_json::from_value(json!({
            "query":"hetong","includeCount":true,"matchMode":"pinyin","filters":{"drives":["d:"]}
        }))
        .unwrap();
        let page = db.search_request(&req, 1).unwrap();
        assert_eq!(page.count, Some(1));
        assert!(!page.has_more);
        assert_eq!(page.items[0].path, r"D:\project\合同.pdf");
        req.query = "bandzip".to_owned();
        req.match_mode = super::super::MatchMode::Literal;
        assert!(db.search_request(&req, 10).unwrap().can_suggest);
        req.fuzzy_fallback = true;
        let page = db.search_request(&req, 10).unwrap();
        assert_eq!(page.count, Some(1));
        assert_eq!(page.items[0].path, r"D:\project\Bandizip.exe");
    }

    #[test]
    fn bounded_drive_search_respects_interleaving_id_reuse_and_cross_window_updates() {
        let mut db = catalog();
        let c = r"C:\samples";
        let d = r"D:\nested";
        let f = r"F:\third";
        for (root, name) in [
            (c, "report-c.txt"),
            (d, "report-d.txt"),
            (f, "report-f.txt"),
        ] {
            add_volume(&mut db, root, vec![entry(root, name, 0)]);
        }
        let drives: Vec<String> = vec!["D:".into()];
        let bound = |db: &Store| spans::lookup(&db.connection, &drives).unwrap();
        assert_eq!(bound(&db), Some((2, 2)));
        let add = |db: &mut Store, root: &str, name: &str| {
            db.reconcile(
                Path::new(root),
                &[],
                &[FileChange {
                    path: Path::new(root).join(name),
                    entry: Some(entry(root, name, 0)),
                }],
            )
            .unwrap();
        };
        add(&mut db, d, "report-new.txt");
        assert_eq!(bound(&db), Some((2, 4)));
        assert!(db.drop_root(Path::new(d)).unwrap());
        add(&mut db, c, "report-reused.txt");
        add_volume(&mut db, d, vec![entry(d, "report-d.txt", 0)]);
        add(&mut db, c, "hidden-report.txt");
        add(&mut db, d, "report-new.txt");
        let mut request: Request = serde_json::from_value(json!({
            "query":"report","includeCount":true,"filters":{"drives":["D:"],"kind":"file"}
        }))
        .unwrap();
        let check = |db: &Store, req: &Request| {
            let page = db.search_request(req, 20).unwrap();
            assert_eq!(page.items.len(), 2);
            assert!(page.items.iter().all(|r| r.path.starts_with(d)));
        };
        check(&db, &request);
        request.query.clear();
        request.include_count = false;
        check(&db, &request);
        // A writer unaware of the optional accelerator leaves bounds stale.
        db.connection
            .execute_batch("DELETE FROM root_spans; UPDATE stats SET version=version+1")
            .unwrap();
        assert_eq!(bound(&db), None);
        check(&db, &request);
        spans::install(&mut db.connection).unwrap();
        assert!(db.spans_pending().unwrap());
        assert!(!db.advance_spans().unwrap());
        assert!(bound(&db).is_some());
        check(&db, &request);
    }

    #[test]
    fn upgrading_spans_is_resumable_and_never_hides_old_or_new_rows() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("legacy.db");
        let root = r"D:\文件";
        let query: Request = serde_json::from_value(json!({
           "query":"old", "includeCount":true, "filters":{"drives":["D:"]}
        }))
        .unwrap();
        let old = Connection::open(&path).unwrap();
        old.execute_batch(SCHEMA).unwrap();
        old.pragma_update(None, "application_id", APPLICATION_ID)
            .unwrap();
        old.pragma_update(None, "user_version", SCHEMA_VERSION)
            .unwrap();
        let mut db = Store { connection: old };
        add_volume(
            &mut db,
            root,
            (0..8300)
                .map(|n| entry(root, &format!("old-{n:04}.txt"), 0))
                .collect(),
        );
        db.set_checkpoint(Path::new(root), Some("original"))
            .unwrap();
        drop(db);
        let reader = Store::reader(&path).unwrap();
        let total = || reader.search_request(&query, 10).unwrap().count.unwrap();
        assert_eq!(total(), 8300);
        let mut writer = Store::open(&path).unwrap();
        assert!(writer.advance_spans().unwrap());
        let prev = writer.progress().unwrap();
        assert_eq!(
            spans::lookup(&reader.connection, &query.filters.drives).unwrap(),
            None
        );
        assert_eq!(total(), 8300);
        drop(writer);
        let mut writer = Store::open(&path).unwrap();
        assert_eq!(writer.progress().unwrap(), prev);
        assert_eq!(
            writer.checkpoint(Path::new(root)).unwrap().as_deref(),
            Some("original")
        );
        let change = FileChange {
            path: Path::new(root).join("old-new.txt"),
            entry: Some(entry(root, "old-new.txt", 0)),
        };
        writer.reconcile(Path::new(root), &[], &[change]).unwrap();
        assert_eq!(total(), 8301);
        assert!(!writer.advance_spans().unwrap());
        assert_eq!(
            spans::lookup(&reader.connection, &query.filters.drives).unwrap(),
            Some((1, 8301))
        );
        assert_eq!(total(), 8301);
    }

    #[test]
    fn missing_one_of_multiple_spans_restores_the_complete_query() {
        let mut db = catalog();
        for root in [r"C:\", r"D:\first", r"D:\second", r"F:\"] {
            add_volume(&mut db, root, vec![entry(root, "needle", 0)]);
        }
        db.connection
            .execute(
                "DELETE FROM root_spans WHERE root=?",
                [key_for(Path::new(r"D:\first")).unwrap()],
            )
            .unwrap();
        let req: Request = serde_json::from_value(json!({"query":"needle","includeCount":true,
                 "filters":{"drives":["D:","F:"]}}))
        .unwrap();
        assert_eq!(
            spans::lookup(&db.connection, &req.filters.drives).unwrap(),
            None
        );
        assert_eq!(db.search_request(&req, 1).unwrap().count, Some(3));
        let mut req = req;
        req.offset = 1;
        let second = db.search_request(&req, 1).unwrap();
        assert_eq!(second.items[0].path, r"D:\second\needle");
        assert!(second.has_more);
    }

    #[test]
    #[ignore = "manual timing using a temporary, in-memory index"]
    fn drive_filter_benchmark() {
        let mut db = catalog();
        for drive in ["C:", "D:", "E:", "F:"] {
            let root = format!(r"{drive}\data");
            let rows = (0..25_000)
                .map(|n| entry(&root, &format!("report-{n:05}.pdf"), 0))
                .collect();
            add_volume(&mut db, &root, rows);
        }
        for query in ["report-002", "report-", ""] {
            for drives in [vec![], vec!["D:"], vec!["D:", "F:"]] {
                let req: Request =
                    serde_json::from_value(json!({"query":query,"includeCount":true,
                    "filters":{"drives":drives,"kind":"file"}}))
                    .unwrap();
                let mut elapsed = [Vec::new(), Vec::new()];
                let mut front = [Vec::new(), Vec::new()];
                let expected = if query == "report-002" { 100 } else { 25_000 }
                    * if drives.is_empty() { 4 } else { drives.len() };
                let mut req = req;
                for round in 0..11 {
                    let mut baseline = None;
                    for mode in [round % 2, 1 - round % 2] {
                        // Toggle only the accelerator, keeping the same connection
                        // and data. Alternate first run to reduce cache bias.
                        db.connection.execute(
                        "UPDATE span_progress SET version=(SELECT version FROM stats WHERE id=1)-? WHERE id=1",
                        [(1-mode) as i64],
                    ).unwrap();
                        req.include_count = false;
                        let start = std::time::Instant::now();
                        let initial = db.search_request(&req, 500).unwrap();
                        front[mode].push(start.elapsed());
                        assert_eq!(initial.items.len(), expected.min(500));
                        assert_eq!(initial.has_more, expected > 500);
                        req.include_count = true;
                        let start = std::time::Instant::now();
                        let page = db.search_request(&req, 500).unwrap();
                        elapsed[mode].push(start.elapsed());
                        assert_eq!(page.count, Some(expected as u64));
                        assert_eq!(page.items.len(), expected.min(500));
                        let paths = page
                            .items
                            .into_iter()
                            .map(|item| item.path)
                            .collect::<Vec<_>>();
                        assert!(
                            initial
                                .items
                                .iter()
                                .map(|entry| &entry.path)
                                .eq(paths.iter())
                        );
                        if let Some(previous) = &baseline {
                            assert_eq!(previous, &paths)
                        }
                        baseline = Some(paths);
                    }
                }
                for mode in [0, 1] {
                    front[mode].sort_unstable();
                    elapsed[mode].sort_unstable();
                    eprintln!(
                        "spans={mode} query={query:?} drives={drives:?} n={expected} first_page={:?} page_with_count={:?}",
                        front[mode][5], elapsed[mode][5]
                    );
                }
            }
        }
    }

    #[test]
    fn type_order_groups_folders_and_sorts_the_full_result_before_paging() {
        let mut store = catalog();
        let base = r"D:\type";
        let root = Path::new(base);
        let generation = store.begin_scan(root).unwrap();
        let data = vec![
            entry(base, "item-b.txt", 0),
            entry(base, "item-c.mP4", 0),
            entry(base, "item-folder.pdf", 16),
            entry(base, "item-d.pdf", 0),
            entry(base, "item-a.TXT", 0),
        ];
        store
            .apply_snapshots(root, generation, &[snapshot(base, data)])
            .unwrap();
        store.finish_scan(root, generation).unwrap();
        let page = |descending: bool, offset: usize| {
            let request: Request = serde_json::from_value(
                json!({"query":"item","order":"type","descending":descending,"offset":offset}),
            )
            .unwrap();
            store
                .search_request(&request, 2)
                .unwrap()
                .items
                .into_iter()
                .map(|row| row.name)
                .collect::<Vec<_>>()
        };
        assert_eq!(page(false, 0), ["item-folder.pdf", "item-c.mP4"]);
        assert_eq!(page(false, 2), ["item-d.pdf", "item-a.TXT"]);
        assert_eq!(page(false, 4), ["item-b.txt"]);
        assert_eq!(page(true, 0), ["item-folder.pdf", "item-a.TXT"]);
        assert_eq!(page(true, 2), ["item-b.txt", "item-d.pdf"]);
    }

    #[test]
    fn scoped_search_filters_before_paging_and_uses_literal_directory_boundaries() {
        let mut store = catalog();
        let drive = r"D:\";
        let base = r"D:\Äbc%_";
        let nested = r"D:\Äbc%_\child";
        for (root, dirs) in [
            (r"C:\", vec![r"C:\", r"C:\Äbc%_"]),
            (drive, vec![drive, r"D:\Äbc%_2", r"D:\ÄbcZZ", base, nested]),
        ] {
            let root = Path::new(root);
            let generation = store.begin_scan(root).unwrap();
            let snapshots: Vec<_> = dirs
                .into_iter()
                .map(|dir| {
                    snapshot(
                        dir,
                        vec![
                            entry(dir, "共同.txt", 0),
                            entry(dir, "共同隐藏.txt", HIDDEN),
                        ],
                    )
                })
                .collect();
            store.apply_snapshots(root, generation, &snapshots).unwrap();
            store.finish_scan(root, generation).unwrap();
        }
        let search = |scope: &str, query: &str, offset, hidden| {
            store
                .search_request(
                    &Request {
                        query: query.into(),
                        scope: Some(scope.into()),
                        show_hidden: hidden,
                        show_protected: hidden,
                        include_count: true,
                        offset,
                        ..Default::default()
                    },
                    1,
                )
                .unwrap()
        };
        let first = search("d:/äBC%_/", "共同", 0, false);
        assert!(first.scope_covered && first.has_more);
        assert_eq!(first.count, Some(2));
        assert_eq!(first.items[0].path, child_path(base, "共同.txt"));
        let second = search(r"D:\Äbc%_", "共同", 1, false);
        assert!(!second.has_more);
        assert_eq!(second.items[0].path, child_path(nested, "共同.txt"));
        assert_eq!(search(base, "共同", 0, true).count, Some(4));
        assert_eq!(search(base, "ext:txt", 0, false).count, Some(2));
        assert_eq!(search(base, "size:>1b", 0, true).count, Some(4));
        assert_eq!(search(base, "file: size:14", 0, false).count, Some(2));
        assert_eq!(search(nested, "file:", 0, true).count, Some(2));
        assert_eq!(search(drive, "共同", 0, false).count, Some(5));
        assert_eq!(search("d:/", "size:14", 0, false).count, Some(5));
        assert_eq!(
            search(base, "共同 ext:TXT size:<15", 0, false).count,
            Some(2)
        );
        for path in ["", "D:", r"D:\Missing", r"D:\Äbc%_\..", r"\\server\missing"] {
            let page = search(path, "共同", 0, true);
            assert!(!page.scope_covered && !page.has_more && page.items.is_empty());
            assert_eq!(page.count, Some(0));
        }
    }

    #[test]
    fn combined_filters_apply_before_page_and_count() {
        let mut store = catalog();
        let root = Path::new(r"D:\");
        let base = r"D:\old";
        let day = 1_700_000_000_000i64;
        let generation = store.begin_scan(root).unwrap();
        let mut entries = Vec::new();
        for (name, size, ms, attrs) in [
            ("图-HIDDEN.jpg", 101, 1, HIDDEN),
            ("图-System.png", 101, 1, HIDDEN | SYSTEM),
            ("图-old.JPG", 100, 0, 0),
            ("图-临时.png", 101, 1, 0),
            ("图-a.JPG", 100, 0, 0),
            ("图-small.jpg", 99, 1, 0),
            ("图-early.png", 101, -1, 0),
            ("图-before.png", 101, 3, 0),
            ("图-large.png", 103, 1, 0),
            ("图-b.png", 102, 2, 0),
            ("图-c.jpeg", 101, 1, 0),
            ("别的.jpg", 101, 1, 0),
        ] {
            let mut e = entry(base, name, attrs);
            e.size = Some(size);
            e.modified = Some(day + ms);
            entries.push(e);
        }
        let mut other = entry(r"D:\old2", "图-sibling.jpg", 0);
        other.size = Some(101);
        other.modified = Some(day);
        store
            .apply_snapshots(
                root,
                generation,
                &[snapshot(base, entries), snapshot(r"D:\old2", vec![other])],
            )
            .unwrap();
        let mut request: Request = serde_json::from_value(json!({
            "query":"file:图 ext:jpg;png;jpeg size:>98",
            "filters":{
                "kind":"file", "extensions":["JPG","pnG","jpg","gif"],
                "minBytes":100, "maxBytes":102,
                "modifiedFrom":day, "modifiedBefore":day+3,
                "excludeWords":["OLD","临"]
            },
            "scope":base,"includeCount":true
        }))
        .unwrap();
        let page = store.search_request(&request, 1).unwrap();
        assert_eq!(page.count, Some(2));
        assert!(page.has_more && page.scope_covered);
        assert_eq!(page.items[0].name, "图-a.JPG");
        request.offset = 1;
        let page = store.search_request(&request, 1).unwrap();
        assert_eq!(page.count, Some(2));
        assert!(!page.has_more);
        assert_eq!(page.items[0].name, "图-b.png");
        request.offset = 0;
        request.show_hidden = true;
        assert_eq!(store.search_request(&request, 10).unwrap().count, Some(3));
        request.show_protected = true;
        assert_eq!(store.search_request(&request, 10).unwrap().count, Some(4));
        request.query = " ".into();
        assert_eq!(store.search_request(&request, 10).unwrap().count, Some(5));
        request.scope = Some(r"D:\missing".into());
        let page = store.search_request(&request, 1).unwrap();
        assert!(!page.scope_covered && !page.has_more && page.items.is_empty());
        assert_eq!(page.count, Some(0));
    }

    #[test]
    fn filter_only_queries_and_typed_constraints_intersect() {
        let mut store = catalog();
        let base = r"D:\Résumé";
        let root = Path::new(base);
        let generation = store.begin_scan(root).unwrap();
        let mut missing = entry(base, "no-date.jpg", 0);
        missing.modified = None;
        let mut ancient = entry(base, "OLD.md", 0);
        ancient.modified = Some(-1);
        store
            .apply_snapshots(
                root,
                generation,
                &[snapshot(
                    base,
                    vec![
                        entry(base, "目录", 16),
                        entry(base, "Résumé.jpg", 0),
                        entry(base, "临时.JPG", 0),
                        entry(base, "A COPY.txt", 0),
                        entry(base, "OR.txt", 0),
                        missing,
                        ancient,
                    ],
                )],
            )
            .unwrap();
        let count = |query: &str, filters: Value| {
            let req:Request=serde_json::from_value(json!({
                "query":query,"filters":filters,"includeCount":true,"showHidden":true,"showProtected":true
            })).unwrap();
            store.search_request(&req, 30).unwrap().count.unwrap()
        };
        assert_eq!(count("", json!({})), 0);
        assert_eq!(count(" ", json!({"extensions":[], "excludeWords":[]})), 0);
        assert_eq!(count("", json!({"kind":"folder"})), 1);
        assert_eq!(count("", json!({"kind":"file"})), 6);
        assert_eq!(count("", json!({"maxBytes":u64::MAX})), 6);
        assert_eq!(count("", json!({"minBytes":u64::MAX})), 0);
        assert_eq!(count("", json!({"modifiedFrom":-1, "modifiedBefore":0})), 1);
        assert_eq!(count("", json!({"modifiedFrom":2})), 5);
        assert_eq!(count("jpg", json!({"modifiedBefore":3})), 2);
        assert_eq!(
            count(
                "",
                json!({"excludeWords":["résumé","A copy","or","临","x\" OR \"y"]})
            ),
            3
        );
        assert_eq!(count("txt", json!({"excludeWords":["OR"]})), 1);
        assert_eq!(count("é", json!({"excludeWords":["É"]})), 0);
        assert_eq!(count("ext:jpg;txt", json!({"extensions":["jpg","md"]})), 3);
        assert_eq!(count("file: size:>=14", json!({"maxBytes":14})), 6);
        for (query, filters) in [
            ("ext:jpg", json!({"extensions":["txt"]})),
            ("*.md", json!({"extensions":["txt"]})),
            ("folder:", json!({"kind":"file"})),
            ("file:", json!({"kind":"folder"})),
            ("size:>14", json!({"maxBytes":14})),
            ("size:<14", json!({"minBytes":14})),
            ("folder:", json!({"minBytes":0})),
            ("", json!({"kind":"folder","extensions":["jpg"]})),
            ("", json!({"minBytes":10,"maxBytes":9})),
            ("", json!({"modifiedFrom":2,"modifiedBefore":2})),
        ] {
            assert_eq!(count(query, filters), 0, "{query}");
        }
    }

    #[test]
    fn picker_suffixes_restrict_the_result_before_offset_limit_and_count() {
        let mut names = (0..1310)
            .map(|i| format!("report{i:04}.gz"))
            .collect::<Vec<_>>();
        names.extend(
            [
                "report9999.TaR.gZ",
                "report9998.zip",
                "report9997.EXTRA.É",
                "report9996.tar.gz.txt",
            ]
            .map(str::to_owned),
        );
        let db = demo_store(&names);
        let select = |pattern: &str, offset: usize| {
            let args = ["--pick-file", "--filter", pattern].map(str::to_owned);
            let p = crate::picker::parse(&args).unwrap().unwrap();
            let mut query = json!({"query":"report","filters":{"drives":["D:"]},"order":"name","offset":offset,"includeCount":true});
            p.restrict_index(&mut query);
            let request: Request = serde_json::from_value(query).unwrap();
            db.search_request(&request, 1).unwrap()
        };
        let one = select("*.tar.gz", 0);
        assert_eq!(one.count, Some(1));
        assert_eq!(one.items[0].name, "report9999.TaR.gZ");
        assert!(!one.has_more);
        let first = select("*.zip;*.tar.gz", 0);
        assert_eq!(first.count, Some(2));
        assert!(first.has_more);
        assert_eq!(first.items[0].name, "report9998.zip");
        let second = select("*.zip;*.tar.gz", 1);
        assert!(!second.has_more);
        assert_eq!(second.items[0].name, one.items[0].name);
        assert_eq!(select("*.extra.é", 0).items[0].name, "report9997.EXTRA.É");
        assert_eq!(select("*.gz", 0).count, Some(1311));
        // Cached statements must not keep suffixes from a previous call.
        assert_eq!(select("*.sql.gz", 0).count, Some(0));
    }

    #[test]
    fn invalid_filters_are_rejected_instead_of_widening_the_search() {
        for invalid in [
            Value::Null,
            json!("file"),
            json!({"kind":"all"}),
            json!({"drives":"C:"}),
            json!({"drives":null}),
            json!({"drives":["C:", "D"]}),
            json!({"drives":[""]}),
            json!({"drives":[r"C:\"]}),
            json!({"drives":["*:"]}),
            json!({"drives":["Ｃ:"]}),
            json!({"drives":vec!["D:";27]}),
            json!({"ext":"txt"}),
            json!({"extensions":"jpg"}),
            json!({"extensions":[".jpg"]}),
            json!({"extensions":["jpg",""]}),
            json!({"extensions":["*.jpg"]}),
            json!({"extensions":["x/y"]}),
            json!({"extensions":[true]}),
            json!({"extensions":vec!["a";257]}),
            json!({"fileSuffixes":["gz"]}),
            json!({"fileSuffixes":[".tar."]}),
            json!({"fileSuffixes":[".tar..gz"]}),
            json!({"fileSuffixes":[".tar|.zip"]}),
            json!({"fileSuffixes":[".tar*"]}),
            json!({"fileSuffixes":[".x;y"]}),
            json!({"fileSuffixes":[".tar/gz"]}),
            json!({"fileSuffixes":vec![".t";257]}),
            json!({"minBytes":-1}),
            json!({"maxBytes":1.5}),
            json!({"modifiedBefore":"2"}),
            json!({"modifiedFrom":u64::MAX}),
            json!({"excludeWords":["   "]}),
            json!({"excludeWords":["x\u{1}"]}),
            json!({"excludeWords":vec!["a";33]}),
            json!({"excludeWords":["a".repeat(256)]}),
            json!({"excludeWords":vec!["b".repeat(255);17]}),
        ] {
            assert!(
                serde_json::from_value::<Request>(json!({"query":"x","filters":invalid})).is_err(),
                "{invalid}"
            );
        }
    }

    #[test]
    fn size_filters_are_exact_and_file_only() {
        let mut store = catalog();
        let base = r"D:\Sample";
        let root = Path::new(base);
        let generation = store.begin_scan(root).unwrap();
        let mut entries = vec![entry(base, "reports", 16)];
        for size in [0u64, 1, 1536, 10 << 20, (10 << 20) + 1, 1 << 32] {
            let mut item = entry(base, &format!("report-{size}.txt"), 0);
            item.size = Some(size);
            entries.push(item);
        }
        store
            .apply_snapshots(root, generation, &[snapshot(base, entries)])
            .unwrap();
        let search = |query: &str| store.search(query, 0, 100, true, true, true);
        for (query, count) in [
            ("size:>10mb", 2),
            ("size:>=10MiB", 3),
            ("file:size:1.5kb", 1),
            ("SIZE:0B", 1),
            ("size:<=0", 1),
            ("size:<1.1b", 2),
            ("size:>1.1B", 4),
            ("size:0.1b", 0),
            ("size:>=0", 6),
            ("report ext:txt size:>10M size:<4gb", 1),
            ("size:<1 size:>1", 0),
        ] {
            let page = search(query).unwrap();
            assert_eq!(page.count, Some(count), "{query}");
            assert!(page.items.iter().all(|e| !e.is_dir));
        }
        for query in [
            "size:",
            "size:>wat",
            "size:-1",
            "size:3.4.5gb",
            "size:1tbxyz",
            "size:9223372036854775807GB",
            "folder: size:>0",
        ] {
            assert!(search(query).is_err(), "{query}");
        }
    }

    #[test]
    fn query_substrings_and_visibility() {
        let mut store = catalog();
        let base = r"D:\青屿";
        let root = Path::new(base);
        let generation = store.begin_scan(root).unwrap();
        store
            .apply_snapshots(
                root,
                generation,
                &[snapshot(
                    base,
                    vec![
                        entry(base, "青屿 试验版.txt", 0),
                        entry(base, "青屿 日常版.txt", HIDDEN),
                        entry(base, "青屿 隐藏系统.ini", HIDDEN | SYSTEM),
                        entry(base, "青屿 系统项.csv", SYSTEM),
                        entry(base, "青屿 目录", 16),
                        entry(base, "b青屿.txt", 0),
                    ],
                )],
            )
            .unwrap();
        store.finish_scan(root, generation).unwrap();
        let page = store.search("青", 0, 2, false, false, true).unwrap();
        assert_eq!(page.count, Some(4));
        assert!(page.has_more);
        assert_eq!(page.items.len(), 2);
        assert_eq!(
            store
                .search("青屿", 2, 10, false, false, false)
                .unwrap()
                .items
                .len(),
            2
        );
        assert_eq!(
            store
                .search("folder:屿", 0, 16, false, false, true)
                .unwrap()
                .count,
            Some(1)
        );
        assert_eq!(
            store
                .search("file:屿 ext:txt|.CSV", 0, 16, true, false, true)
                .unwrap()
                .count,
            Some(4)
        );
        assert_eq!(
            store
                .search("屿 \"试验版\" ext:txt", 0, 16, true, false, true)
                .unwrap()
                .items[0]
                .name,
            "青屿 试验版.txt"
        );
        assert_eq!(
            store
                .search("\"青屿 隐藏\" *.ini", 0, 16, true, true, true)
                .unwrap()
                .count,
            Some(1)
        );
        assert_eq!(
            store
                .search("folder:file: ext:txt", 0, 16, true, true, true)
                .unwrap()
                .count,
            Some(0)
        );
        assert_eq!(
            store
                .search("\u{1}", 0, 16, false, false, true)
                .unwrap()
                .count,
            Some(0)
        );
    }

    #[test]
    fn replay_checkpoint_and_subtree_consistency() {
        let mut store = catalog();
        let base = r"D:\demo";
        let dir = r"D:\demo\Sub";
        let renamed = r"D:\demo\sub";
        let root = Path::new(base);
        let generation = store.begin_scan(root).unwrap();
        store
            .apply_snapshots(
                root,
                generation,
                &[
                    snapshot(base, vec![entry(base, "Sub", 16)]),
                    snapshot(dir, vec![entry(dir, "Apple.txt", 0)]),
                ],
            )
            .unwrap();
        store.finish_scan(root, generation).unwrap();
        store.set_checkpoint(root, Some("USN 400")).unwrap();
        assert_eq!(store.checkpoint(root).unwrap().as_deref(), Some("USN 400"));

        store
            .reconcile(
                root,
                &[
                    snapshot(base, vec![entry(base, "sub", 16)]),
                    snapshot(renamed, vec![entry(renamed, "Apple.txt", 0)]),
                ],
                &[],
            )
            .unwrap();
        assert_eq!(
            store.search("ap", 0, 10, true, true, false).unwrap().items[0].path,
            r"D:\demo\sub\Apple.txt"
        );

        let deleted = FileChange {
            path: PathBuf::from(r"D:\demo\sub\Apple.txt"),
            entry: None,
        };
        let inserted = FileChange {
            path: PathBuf::from(r"D:\demo\sub\Banana.txt"),
            entry: Some(entry(renamed, "Banana.txt", HIDDEN)),
        };
        store.reconcile(root, &[], &[deleted, inserted]).unwrap();
        assert_eq!(
            store
                .search("Apple", 0, 10, true, true, true)
                .unwrap()
                .count,
            Some(0)
        );
        assert_eq!(
            store.search("an", 0, 10, true, false, true).unwrap().count,
            Some(1)
        );
        assert_eq!(store.indexed_count().unwrap(), 2);
        store.purge_descendants(root, Path::new(renamed)).unwrap();
        assert_eq!(store.indexed_count().unwrap(), 1);
        assert_eq!(
            store.search("sub", 0, 10, true, true, true).unwrap().count,
            Some(1)
        );

        let replacement = store.begin_scan(root).unwrap();
        assert_eq!(store.checkpoint(root).unwrap(), None);
        assert!(store.finish_scan(root, generation).is_err());
        store
            .apply_snapshots(root, replacement, &[snapshot(base, Vec::new())])
            .unwrap();
        store.finish_scan(root, replacement).unwrap();
        assert_eq!(store.indexed_count().unwrap(), 0);
    }

    #[test]
    fn persisted_reader_and_old_database_guard() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("qingyu-index-store-{}-{nonce}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let previous = dir.join("legacy.db");
        let current = dir.join("rust.db");
        {
            let old = Connection::open(&previous).unwrap();
            old.execute_batch("PRAGMA application_id=0x51594e49; PRAGMA user_version=1; CREATE TABLE sentinel(value); INSERT INTO sentinel VALUES('旧内容');").unwrap();
        }
        let before = std::fs::read(&previous).unwrap();
        assert!(Store::open(&previous).is_err());
        assert_eq!(before, std::fs::read(&previous).unwrap());

        let alpha = r"D:\demo";
        let beta = r"D:\demo-old";
        {
            let mut writer = Store::open(&current).unwrap();
            let reader = Store::reader(&current).unwrap();
            assert_eq!(reader.progress().unwrap(), (0, 0));
            for root in [alpha, beta] {
                let root_path = Path::new(root);
                let generation = writer.begin_scan(root_path).unwrap();
                writer
                    .apply_snapshots(
                        root_path,
                        generation,
                        &[snapshot(root, vec![entry(root, "展览.txt", 0)])],
                    )
                    .unwrap();
                writer.finish_scan(root_path, generation).unwrap();
                writer
                    .set_checkpoint(root_path, Some("signed-test-anchor"))
                    .unwrap();
            }
            assert_eq!(reader.indexed_count().unwrap(), 2);
            assert_eq!(
                reader
                    .search("展", 0, 10, false, false, true)
                    .unwrap()
                    .count,
                Some(2)
            );
            writer.drop_root(Path::new(alpha)).unwrap();
            assert_eq!(reader.indexed_count().unwrap(), 1);
            assert_eq!(
                reader
                    .search("展", 0, 10, false, false, true)
                    .unwrap()
                    .items[0]
                    .path,
                r"D:\demo-old\展览.txt"
            );
        }
        {
            let restarted = Store::reader(&current).unwrap();
            assert_eq!(
                restarted.checkpoint(Path::new(beta)).unwrap().as_deref(),
                Some("signed-test-anchor")
            );
            assert_eq!(
                restarted.roots().unwrap(),
                vec![PathBuf::from(r"D:\DEMO-OLD")]
            );
            assert!(!restarted.has_root(Path::new(alpha)).unwrap());
            assert!(
                restarted
                    .contains_directory(Path::new(beta), Path::new(beta))
                    .unwrap()
            );
        }
        std::fs::remove_file(previous).unwrap();
        std::fs::remove_file(current).unwrap();
        for name in ["rust.db-wal", "rust.db-shm"] {
            let path = dir.join(name);
            if let Err(error) = std::fs::remove_file(&path) {
                assert_eq!(error.kind(), std::io::ErrorKind::NotFound, "{path:?}");
            }
        }
        std::fs::remove_dir(dir).unwrap();
    }

    fn demo_store(names: &[String]) -> Store {
        let mut db = catalog();
        let dir = r"D:\Demo";
        let root = Path::new(dir);
        let generation = db.begin_scan(root).unwrap();
        let files = names
            .iter()
            .map(|name| entry(dir, name, if name.contains("隐藏") { HIDDEN } else { 0 }))
            .collect();
        db.apply_snapshots(root, generation, &[snapshot(dir, files)])
            .unwrap();
        db.finish_scan(root, generation).unwrap();
        db
    }

    fn matched(
        db: &Store,
        query: &str,
        mode: super::super::MatchMode,
        offset: usize,
        limit: usize,
    ) -> SearchPage {
        db.search_request(
            &Request {
                query: query.into(),
                match_mode: mode,
                include_count: true,
                offset,
                ..Default::default()
            },
            limit,
        )
        .unwrap()
    }

    fn fallback(db: &Store, query: &str) -> SearchPage {
        db.search_request(
            &Request {
                query: query.into(),
                fuzzy_fallback: true,
                include_count: true,
                ..Default::default()
            },
            120,
        )
        .unwrap()
    }

    #[test]
    fn explicit_sort_uses_all_matching_rows_before_paging() {
        let db = demo_store(
            &[
                "甲合同.txt",
                "乙合同.txt",
                "丙合同.txt",
                "丁合同.txt",
                "无关文档.pdf",
            ]
            .map(str::to_string),
        );
        db.connection.execute_batch("UPDATE items SET size=CASE name WHEN '甲合同.txt' THEN 7 WHEN '乙合同.txt' THEN 66 WHEN '丙合同.txt' THEN 101 ELSE 2 END;").unwrap();
        for (term, mode) in [("合同", "literal"), ("hetong", "pinyin")] {
            let mut query:Request=serde_json::from_value(json!({"query":term,"matchMode":mode,"order":"size","descending":true,"includeCount":true})).unwrap();
            let page = db.search_request(&query, 2).unwrap();
            assert_eq!(page.count, Some(4));
            assert_eq!(
                page.items
                    .iter()
                    .map(|e| e.size.unwrap())
                    .collect::<Vec<_>>(),
                vec![101, 66]
            );
            assert!(page.has_more);
            query.offset = 2;
            let next = db.search_request(&query, 2).unwrap();
            assert!(!next.has_more);
            assert_eq!(
                next.items
                    .iter()
                    .map(|e| e.size.unwrap())
                    .collect::<Vec<_>>(),
                vec![7, 2]
            );
        }
    }

    #[test]
    fn cancelled_request_does_not_block_new_search_on_same_connection() {
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        };
        let db = demo_store(&["zz".to_owned(), "ab".to_owned(), "cd".to_owned()]);
        let mut q:Request=serde_json::from_value(json!({"filters":{"kind":"file"},"order":"name","showHidden":true,"showProtected":true})).unwrap();
        let stale = Arc::new(AtomicBool::new(true));
        assert!(db.search_while(&q, 2, stale.clone()).is_err());
        stale.store(false, Ordering::Release);
        let page = db.search_while(&q, 2, stale.clone()).unwrap();
        assert_eq!(page.items[0].name, "ab");
        stale.store(true, Ordering::Release);
        q.query = "zz".to_owned();
        assert_eq!(db.search_request(&q, 2).unwrap().items[0].name, "zz");
    }

    #[test]
    fn fallback_never_mixes_matches_or_builds_an_index() {
        let mut db = Store {
            connection: Connection::open_in_memory().unwrap(),
        };
        db.connection.execute_batch(SCHEMA).unwrap();
        let root = Path::new(r"D:\Demo");
        let generation = db.begin_scan(root).unwrap();
        let publish = |db: &mut Store, names: &[&str]| {
            db.apply_snapshots(
                root,
                generation,
                &[snapshot(
                    r"D:\Demo",
                    names
                        .iter()
                        .map(|name| entry(r"D:\Demo", name, 0))
                        .collect(),
                )],
            )
            .unwrap();
        };
        publish(&mut db, &["Bandizip.exe", "青屿.txt"]);
        let empty = matched(&db, "bandzip", super::super::MatchMode::Literal, 0, 120);
        assert!(empty.items.is_empty() && empty.can_suggest);
        assert_eq!(fallback(&db, "bandzip").items[0].name, "Bandizip.exe");
        assert!(fallback(&db, "qy").items.is_empty());
        assert!(!db.has_pinyin().unwrap());
        publish(&mut db, &["Bandizip.exe", "Bandzip.TXT"]);
        let exact = fallback(&db, "bandzip");
        assert_eq!(exact.count, Some(1));
        assert_eq!(exact.items[0].name, "Bandzip.TXT");
        assert!(exact.matches.kinds.is_empty() && !exact.can_suggest);
        let off = db
            .search_request(
                &Request {
                    query: "bandzip".into(),
                    offset: 1,
                    fuzzy_fallback: true,
                    ..Default::default()
                },
                1,
            )
            .unwrap();
        assert!(off.items.is_empty() && !off.can_suggest);
        assert_eq!(
            fallback(&db, "bandzip ext:exe").items[0].name,
            "Bandizip.exe"
        );
        assert!(!db.has_pinyin().unwrap());
    }

    #[test]
    fn intelligent_search_recovers_missing_letters_without_matching_every_zip() {
        use super::super::MatchMode::*;
        let mut names: Vec<_> = (0..1600).map(|n| format!("Build{n:07}.zip")).collect();
        names.extend(
            [
                "Bandizip.exe.BAK",
                "Bandizip.exe.tmp",
                "Bandizip.v7.xx.x64.补丁.exe",
                "Bandizip隐藏.exe",
            ]
            .map(String::from),
        );
        let db = demo_store(&names);
        for q in [
            "bandzip",
            "bdzip",
            "banidzip",
            "bandizup",
            "bandiizip",
            "band zip",
        ] {
            let page = fallback(&db, q);
            assert_eq!(page.count, Some(3), "{q}");
            assert!(
                page.items
                    .iter()
                    .all(|item| item.name.starts_with("Bandizip"))
            );
        }
        let typo = fallback(&db, "bandzip ext:exe");
        assert_eq!(typo.matches.suggestion.as_deref(), Some("Bandizip"));
        assert_eq!(typo.count, Some(1));
        for q in [
            "\"bandzip\"",
            "bandzip folder:",
            "bandzip ext:txt",
            "bandzip size:>100mb",
        ] {
            assert_eq!(fallback(&db, q).count, Some(0), "{q}");
        }
        assert_eq!(matched(&db, "bandzip", Literal, 0, 120).count, Some(0));
        assert_eq!(fallback(&db, "bdzip").count, Some(3));
        let filter = Filters {
            exclude_words: vec!["补丁".into()],
            ..Default::default()
        };
        let req = Request {
            query: "bandzip".into(),
            filters: filter,
            fuzzy_fallback: true,
            include_count: true,
            ..Default::default()
        };
        assert_eq!(db.search_request(&req, 4).unwrap().count, Some(2));
        assert!(
            !db.search_request(
                &Request {
                    scope: Some(PathBuf::from(r"D:\Other")),
                    ..req
                },
                4
            )
            .unwrap()
            .scope_covered
        );
    }

    #[test]
    fn unicode_fallback_respects_characters_and_limits() {
        let db = demo_store(
            &[
                "工作总结.txt",
                "工作总结隐藏.txt",
                "年度计划.pdf",
                "会议工作计划.docx",
            ]
            .map(String::from),
        );
        let page = fallback(&db, "工作总节");
        assert_eq!(page.matches.suggestion.as_deref(), Some("工作总结"));
        assert!(!page.matches.partial);
        assert_eq!(page.items.len(), 1);
        assert_eq!(fallback(&db, "年度划计").items[0].name, "年度计划.pdf");
        assert_eq!(fallback(&db, "会议计划").items[0].name, "会议工作计划.docx");
        for text in [
            "工作总",
            "2026",
            "工作 总节",
            "工作总节 ext:pdf",
            "工作总节 folder:",
        ] {
            assert!(fallback(&db, text).matches.kinds.is_empty(), "{text}");
        }
        let many = demo_store(
            &(0..150)
                .map(|n| format!("Bandizip-{n}.txt"))
                .collect::<Vec<_>>(),
        );
        let page = fallback(&many, "bandzip");
        assert_eq!(page.items.len(), 120);
        assert!(page.matches.partial && !page.has_more);
    }

    #[test]
    fn name_and_pinyin_matches_respect_filters_and_preserve_distinct_pages() {
        use super::super::MatchMode::*;
        let db = demo_store(
            &[
                "QY.txt",
                "青屿.png",
                "青屿QY.jpg",
                "工作总结.md",
                "重庆市.csv",
                "银行.docx",
                "行程.pdf",
                "青屿隐藏.doc",
            ]
            .map(String::from),
        );
        let page = matched(&db, "qy", Pinyin, 0, 1);
        assert_eq!(page.items[0].name, "青屿.png");
        assert_eq!(page.matches.kinds, vec!["pinyin"]);
        assert_eq!(page.count, Some(2));
        assert!(page.has_more);
        let last = matched(&db, "qy", Pinyin, 1, 1);
        assert_eq!(last.items[0].name, "青屿QY.jpg");
        assert!(!last.has_more);
        assert_eq!(matched(&db, "qy ext:png", Pinyin, 0, 3).count, Some(1));
        assert_eq!(matched(&db, "qy", Literal, 0, 3).count, Some(2));
        for (q, name) in [
            ("gzzj", "工作总结"),
            ("gongzuozongjie", "工作总结"),
            ("chongqing", "重庆市"),
            ("yinhang", "银行"),
            ("xingcheng", "行程"),
        ] {
            assert_eq!(
                matched(&db, q, Pinyin, 0, 5).items[0]
                    .name
                    .split('.')
                    .next(),
                Some(name),
                "{q}"
            );
        }
        assert_eq!(matched(&db, "\"qingyu\"", Pinyin, 0, 10).count, Some(0));
    }

    #[test]
    fn late_exact_matches_are_promoted_without_losing_paged_hits() {
        use super::super::MatchMode::*;
        let mut names: Vec<_> = (0..620).map(|n| format!("青屿第{n}份.txt")).collect();
        names.extend(["青屿", "青屿.md"].map(String::from));
        let db = demo_store(&names);
        {
            let q = "qingyu";
            let first = matched(&db, q, Pinyin, 0, 1);
            assert!(
                ["青屿", "青屿.md"].contains(&first.items[0].name.as_str()),
                "{q}"
            );
            let mut seen = HashSet::new();
            for offset in (0..names.len()).step_by(113) {
                let page = matched(&db, q, Pinyin, offset, 113);
                assert_eq!(page.count, Some(names.len() as u64));
                for item in page.items {
                    assert!(seen.insert(item.name));
                }
            }
            assert_eq!(seen.len(), names.len());
        }
    }
}
