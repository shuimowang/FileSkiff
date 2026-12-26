//! Optional scan diagnostics. Never invalidate name postings or change the
//! search result version for a change to a diagnostic.
use super::{Result, Store, current_generation, db_error, display_path, key_for, ordinal_upper};
use rusqlite::{Connection, OptionalExtension, params};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

const SCHEMA: &str = "
    CREATE TABLE IF NOT EXISTS coverage (
        root TEXT PRIMARY KEY REFERENCES roots(key) ON DELETE CASCADE,
        generation INTEGER NOT NULL,
        payload TEXT NOT NULL
    ) WITHOUT ROWID;
    CREATE TABLE IF NOT EXISTS coverage_clock (
        id INTEGER PRIMARY KEY CHECK(id=1), revision INTEGER NOT NULL
    );
    INSERT OR IGNORE INTO coverage_clock VALUES(1,0);
    CREATE TRIGGER IF NOT EXISTS coverage_rescan AFTER UPDATE OF generation ON roots
        WHEN old.generation <> new.generation BEGIN
        DELETE FROM coverage WHERE root=old.key;
    END;
    CREATE TRIGGER IF NOT EXISTS coverage_remove AFTER DELETE ON coverage BEGIN
        UPDATE coverage_clock SET revision=revision+1 WHERE id=1;
    END;";

fn installed(db: &Connection) -> Result<bool> {
    db.prepare_cached(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='coverage_clock')",
    )
    .and_then(|mut q| q.query_row([], |row| row.get(0)))
    .map_err(db_error)
}

pub(super) fn install(db: &mut Connection) -> Result<()> {
    if !installed(db)? {
        let tx = db.transaction().map_err(db_error)?;
        tx.execute_batch(SCHEMA).map_err(db_error)?;
        tx.commit().map_err(db_error)?;
    }
    Ok(())
}

impl Store {
    pub(in crate::index) fn read_coverage(&self, root: &Path) -> Result<Option<String>> {
        // Passive windows may open a .95 database before its writer upgrades it.
        if !installed(&self.connection)? {
            return Ok(None);
        }
        self.connection
            .query_row(
                "SELECT c.payload FROM coverage c JOIN roots r ON r.key=c.root
                 WHERE c.root=?1 AND c.generation=r.generation
                   AND length(CAST(c.payload AS BLOB))<=10485760",
                [key_for(root)?],
                |row| row.get(0),
            )
            .optional()
            .map_err(db_error)
    }

    pub(in crate::index) fn write_coverage(&mut self, root: &Path, payload: &str) -> Result<()> {
        let root = key_for(root)?;
        let tx = self.connection.transaction().map_err(db_error)?;
        let generation = current_generation(&tx, &root, 0)?;
        let changed = tx
            .execute(
                "INSERT INTO coverage(root,generation,payload) VALUES(?1,?2,?3)
                 ON CONFLICT(root) DO UPDATE SET
                    generation=excluded.generation, payload=excluded.payload
                 WHERE generation<>excluded.generation OR payload<>excluded.payload",
                params![root, generation, payload],
            )
            .map_err(db_error)?;
        if changed != 0 {
            tx.execute(
                "UPDATE coverage_clock SET revision=revision+1 WHERE id=1",
                [],
            )
            .map_err(db_error)?;
        }
        tx.commit().map_err(db_error)
    }

    pub(in crate::index) fn coverage_stamp(&self) -> Result<i64> {
        if !installed(&self.connection)? {
            return Ok(0);
        }
        self.connection
            .query_row(
                "SELECT revision FROM coverage_clock WHERE id=1",
                [],
                |row| row.get(0),
            )
            .map_err(db_error)
    }

    /// On first journal replay of an old index, find ordinary children that
    /// have a name in their parent but no listing of their own. Page by parent
    /// id so even an index with no gaps regularly yields to cancellation.
    pub(in crate::index) fn missing_directories(
        &self,
        root: &Path,
        stop: &AtomicBool,
    ) -> Result<Vec<PathBuf>> {
        const MAX_PATHS: usize = 8192;
        const MAX_BYTES: usize = 4 * 1024 * 1024;
        if !root.is_absolute() || stop.load(Ordering::Acquire) {
            return Err(incomplete());
        }
        let base = display_path(root)?;
        let key = key_for(root)?;
        let tx = self.connection.unchecked_transaction().map_err(db_error)?;
        let generation = current_generation(&tx, &key, 0)?;
        let mut end = tx
            .prepare(
                "SELECT max(id) FROM (SELECT id FROM dirs INDEXED BY dirs_generation
                 WHERE root=?1 AND generation=?2 AND id>?3 ORDER BY id LIMIT 512)",
            )
            .map_err(db_error)?;
        // Constrain each page to the (dir,name) index. Searching items_kind
        // for every page would repeatedly scan folders on every volume.
        // SQLite's built-in upper() only folds ASCII. Send all non-ASCII
        // names through the exact same ordinal key conversion as put_directory.
        let mut gaps = tx
            .prepare(
                r"SELECT d.path,d.key,i.name FROM dirs d INDEXED BY dirs_generation
                  CROSS JOIN items i ON i.dir=d.id
                  WHERE d.root=?1 AND d.generation=?2 AND d.id>?3 AND d.id<=?4
                    AND +i.folder=1 AND (i.attributes & 1040)=16
                    AND (length(i.name)<>length(CAST(i.name AS BLOB)) OR NOT EXISTS (
                        SELECT 1 FROM dirs x WHERE x.root=d.root AND x.generation=d.generation
                          AND x.key=rtrim(d.key,'\') || '\' || upper(i.name)))",
            )
            .map_err(db_error)?;
        let mut exists = tx
            .prepare("SELECT 1 FROM dirs WHERE root=?1 AND key=?2 AND generation=?3")
            .map_err(db_error)?;
        let mut paths = Vec::new();
        let mut total = 0usize;
        let mut after = 0i64;
        loop {
            if stop.load(Ordering::Acquire) {
                return Err(incomplete());
            }
            let Some(last) = end
                .query_row(params![key, generation, after], |row| {
                    row.get::<_, Option<i64>>(0)
                })
                .map_err(db_error)?
            else {
                return Ok(paths);
            };
            let mut rows = gaps
                .query(params![key, generation, after, last])
                .map_err(db_error)?;
            while let Some(row) = rows.next().map_err(db_error)? {
                if stop.load(Ordering::Acquire) {
                    return Err(incomplete());
                }
                let parent: String = row.get(0).map_err(db_error)?;
                let parent_key: String = row.get(1).map_err(db_error)?;
                let name: String = row.get(2).map_err(db_error)?;
                let path = checked_child(&base, &parent, &parent_key, &name)?;
                if !name.is_ascii()
                    && exists
                        .exists(params![key, key_for(&path)?, generation])
                        .map_err(db_error)?
                {
                    continue;
                }
                total += path.as_os_str().len();
                if paths.len() >= MAX_PATHS || total > MAX_BYTES {
                    return Err(incomplete());
                }
                paths.push(path);
            }
            after = last;
        }
    }
}

fn incomplete() -> String {
    crate::i18n::t(
        "需要重新核对变化的目录。",
        "The changed folder needs to be rescanned.",
    )
    .into()
}

// Rebuild from the caller's trusted root, never join an untrusted path as a
// whole. The worker must also check for reparse points before accessing it.
fn checked_child(root: &str, parent: &str, parent_key: &str, name: &str) -> Result<PathBuf> {
    if ordinal_upper(parent) != parent_key {
        return Err(incomplete());
    }
    let mut parts = parent.trim_end_matches('\\').split('\\');
    for expected in root.trim_end_matches('\\').split('\\') {
        let actual = parts.next().ok_or_else(incomplete)?;
        if ordinal_upper(expected) != ordinal_upper(actual) {
            return Err(incomplete());
        }
    }
    let mut path = PathBuf::from(root);
    for part in parts.chain([name]) {
        path = crate::files::child_path(&path, part)?;
    }
    Ok(path)
}
