//! Optional, conservative rowid bounds for the local search index.
//!
//! A volume is not a contiguous run of rowids. Replays interleave writes,
//! deletion can recycle the highest IDs and one drive can have many roots.
//! Always retain the original root predicate. The bounds only let SQLite
//! seek into a posting list or skip a suffix of unrelated rows.
use super::{Connection, Result, Store, db_error};
use rusqlite::{params, params_from_iter};

const PAGE: i64 = 8192;
const SCHEMA: &str = "
    CREATE TABLE IF NOT EXISTS root_spans(
        root TEXT PRIMARY KEY REFERENCES roots(key) ON DELETE CASCADE,
        first_id INTEGER NOT NULL,
        last_id INTEGER NOT NULL
    ) WITHOUT ROWID;
    CREATE TABLE IF NOT EXISTS span_progress(
        id INTEGER PRIMARY KEY CHECK(id=1), version INTEGER NOT NULL,
        cursor INTEGER NOT NULL, last INTEGER NOT NULL
    );
";
fn installed(db: &Connection) -> Result<bool> {
    db.prepare_cached("SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='span_progress')")
        .and_then(|mut s| s.query_row([], |r| r.get(0)))
        .map_err(db_error)
}
pub(super) fn install(db: &mut Connection) -> Result<()> {
    let tx = db.transaction().map_err(db_error)?;
    tx.execute_batch(SCHEMA).map_err(db_error)?;
    let ready: bool = tx
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM span_progress h JOIN stats s
         ON s.id=h.id AND s.version=h.version WHERE h.id=1)",
            [],
            |r| r.get(0),
        )
        .map_err(db_error)?;
    if !ready {
        tx.execute("DELETE FROM root_spans", []).map_err(db_error)?;
        tx.execute(
            "INSERT OR REPLACE INTO span_progress
             SELECT 1,version,0,coalesce((SELECT max(id) FROM items),0)
             FROM stats WHERE id=1",
            [],
        )
        .map_err(db_error)?;
    }
    tx.commit().map_err(db_error)
}

// A writer that doesn't maintain the bounds advances only stats.version.
// Until the next backfill that mismatch disables the fast path.
pub(super) fn bump(db: &Connection) -> Result<()> {
    if installed(db)? {
        db.prepare_cached(
            "UPDATE span_progress SET version=version+1
             WHERE id=1 AND version=(SELECT version FROM stats WHERE id=1)",
        )
        .and_then(|mut s| s.execute([]))
        .map_err(db_error)?;
    }
    db.execute("UPDATE stats SET version=version+1 WHERE id=1", [])
        .map_err(db_error)?;
    Ok(())
}

// Keep insertion work out of SQLite triggers. One merge per writer batch.
#[derive(Default)]
pub(super) struct Insertions(Option<(i64, i64)>);
impl Insertions {
    pub(super) fn add(&mut self, id: i64) {
        let (lo, hi) = self.0.get_or_insert((id, id));
        *lo = (*lo).min(id);
        *hi = (*hi).max(id);
    }
    pub(super) fn merge(self, db: &Connection, root: &str) -> Result<()> {
        if let Some((lo, hi)) = self.0
            && installed(db)?
        {
            merge(db, root, lo, hi)?;
        }
        Ok(())
    }
}
fn merge(db: &Connection, root: &str, lo: i64, hi: i64) -> Result<()> {
    db.prepare_cached("INSERT INTO root_spans(root,first_id,last_id) VALUES (?1,?2,?3)
        ON CONFLICT(root) DO UPDATE SET first_id=min(first_id,excluded.first_id), last_id=max(last_id,excluded.last_id)
        WHERE excluded.first_id<first_id OR excluded.last_id>last_id")
        .and_then(|mut s|s.execute(params![root,lo,hi])).map_err(db_error)?;
    Ok(())
}
impl Store {
    pub(in crate::index) fn spans_pending(&self) -> Result<bool> {
        self.connection
            .query_row(
                "SELECT cursor<last FROM span_progress WHERE id=1",
                [],
                |r| r.get(0),
            )
            .map_err(db_error)
    }

    // Existing catalogs remain searchable immediately. Reuse the indexer's
    // idle slices, consulting only SQLite, never walking the filesystem.
    pub(in crate::index) fn advance_spans(&mut self) -> Result<bool> {
        let tx = self.connection.transaction().map_err(db_error)?;
        let (cursor, last): (i64, i64) = tx
            .query_row(
                "SELECT cursor,last FROM span_progress WHERE id=1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(db_error)?;
        if cursor >= last {
            return Ok(false);
        }
        let mut next = cursor;
        let mut count = 0;
        {
            let mut scan = tx
                .prepare_cached(
                    "WITH batch AS (
                SELECT i.id AS item,d.root AS root FROM items i CROSS JOIN dirs d ON d.id=i.dir
                WHERE i.id>?1 AND i.id<=?2 ORDER BY i.id LIMIT ?3
            ) SELECT root,min(item),max(item),count(*) FROM batch GROUP BY root",
                )
                .map_err(db_error)?;
            let mut rows = scan.query(params![cursor, last, PAGE]).map_err(db_error)?;
            while let Some(row) = rows.next().map_err(db_error)? {
                let root: String = row.get(0).map_err(db_error)?;
                let hi: i64 = row.get(2).map_err(db_error)?;
                merge(&tx, &root, row.get(1).map_err(db_error)?, hi)?;
                next = next.max(hi);
                count += row.get::<_, i64>(3).map_err(db_error)?;
            }
        }
        if count < PAGE {
            next = last
        }
        tx.execute("UPDATE span_progress SET cursor=? WHERE id=1", [next])
            .map_err(db_error)?;
        tx.commit().map_err(db_error)?;
        Ok(next < last)
    }
}

pub(super) fn lookup(db: &Connection, drives: &[String]) -> Result<Option<(i64, i64)>> {
    if drives.is_empty() || !installed(db)? {
        return Ok(None);
    }
    // If even one selected root lacks a usable span, run the original plan.
    // This also covers an empty root that has never received a row.
    let sql = format!(
        "SELECT min(b.first_id),max(b.last_id),
                count(*)=count(b.root) AND min(b.first_id<=b.last_id)=1
         FROM roots r LEFT JOIN root_spans b ON b.root=r.key
         WHERE EXISTS(SELECT 1 FROM span_progress h JOIN stats s
                      ON s.id=h.id AND s.version=h.version
                      WHERE h.id=1 AND h.cursor=h.last)
         AND substr(r.key,1,3) IN ({})",
        vec!["?"; drives.len()].join(",")
    );
    db.prepare_cached(&sql)
        .and_then(|mut stmt| {
            stmt.query_row(
                params_from_iter(drives.iter().map(|d| format!(r"{d}\"))),
                |r| {
                    let lo: Option<i64> = r.get(0)?;
                    let hi: Option<i64> = r.get(1)?;
                    let complete = r.get::<_, Option<bool>>(2)?.unwrap_or_default();
                    Ok(lo.zip(hi).filter(|(l, h)| complete && *l > 0 && l <= h))
                },
            )
        })
        .map_err(db_error)
}
