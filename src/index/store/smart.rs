//! Intelligent matching is a second path over the ordinary index. Keep every
//! scope and metadata restriction in SQLite before ranking or approximating.
use super::*;
use crate::index::ResultOrder;
use crate::index::phonetic;
use rusqlite::types::Value as Param;

const FRONT: usize = 480;
const CANDIDATES: usize = 1024;
const SUGGESTIONS: usize = 120;
const MAX_TERM: usize = 40;

pub(super) fn pinyin_eligible(word: &str) -> bool {
    (2..=MAX_TERM).contains(&word.len())
        && word.bytes().all(|c| c.is_ascii_alphanumeric())
        && word.bytes().any(|c| c.is_ascii_alphabetic())
}

pub(super) fn fuzzy_eligible(word: &str) -> bool {
    // Do not fan out on tiny fragments, numbers, paths or wildcard syntax.
    (4..=MAX_TERM).contains(&word.chars().count())
        && word.chars().all(char::is_alphanumeric)
        && word.chars().any(char::is_alphabetic)
}

#[derive(Default)]
pub(in crate::index) struct Matches {
    pub kinds: Vec<&'static str>,
    pub suggestion: Option<String>,
    pub partial: bool,
}

struct Hit {
    item: Entry,
    kind: &'static str,
    rank: (u8, usize, usize),
    suggestion: Option<String>,
}

fn phrase(s: &str) -> String {
    format!("\"{}\"", pack_tokens(s).replace('"', "\"\""))
}

fn label(name: &str, folder: bool) -> &str {
    if folder {
        name
    } else {
        name.rsplit_once('.')
            .filter(|(s, _)| !s.is_empty())
            .map_or(name, |(stem, _)| stem)
    }
}

fn rank_text(name: &str, word: &str) -> (u8, usize, usize) {
    let pos = name.find(word).unwrap_or(usize::MAX);
    (
        if name == word {
            0
        } else if pos == 0 {
            2
        } else {
            3
        },
        pos,
        name.len(),
    )
}

fn pronunciation(item: Entry, word: &str) -> Hit {
    let (full, initials) = phonetic::keys(label(&item.name, item.is_dir)).unwrap_or_default();
    let mut rank = rank_text(&full, word).min(rank_text(&initials, word));
    rank.0 += 4;
    Hit {
        item,
        rank,
        kind: "pinyin",
        suggestion: None,
    }
}

// Compare a word and a candidate with one insertion, deletion, substitution
// or adjacent transposition. This is linear, with no edit-distance matrix.
fn near(a: &[char], b: &[char]) -> bool {
    if a.len().abs_diff(b.len()) > 1 {
        return false;
    }
    let i = a.iter().zip(b).take_while(|(a, b)| a == b).count();
    if i == a.len().min(b.len()) {
        return true;
    }
    match a.len().cmp(&b.len()) {
        std::cmp::Ordering::Less => a[i..] == b[i + 1..],
        std::cmp::Ordering::Greater => a[i + 1..] == b[i..],
        std::cmp::Ordering::Equal => {
            a[i + 1..] == b[i + 1..]
                || (i + 1 < a.len()
                    && a[i] == b[i + 1]
                    && a[i + 1] == b[i]
                    && a[i + 2..] == b[i + 2..])
        }
    }
}

fn loose(item: Entry, needle: &[char]) -> Option<Hit> {
    let name = label(&item.name, item.is_dir);
    let mut best = None;
    let mut suggestion = None;
    for segment in name
        .split(|ch: char| !ch.is_alphanumeric())
        .filter(|s| s.chars().count().abs_diff(needle.len()) <= 1)
    {
        let candidate = ordinal_upper(segment).chars().collect::<Vec<_>>();
        if near(needle, &candidate) {
            let start = segment.as_ptr() as usize - name.as_ptr() as usize;
            let rank = (8, start, name.len());
            if best.is_none_or(|previous| rank < previous) {
                best = Some(rank);
                suggestion = Some(segment.to_owned());
            }
        }
    }
    if let Some(rank) = best {
        return Some(Hit {
            item,
            kind: "similar",
            rank,
            suggestion,
        });
    }
    // Match ordered letters with a bounded gap. Keep the shortest window,
    // so "bdzip" can find "Bandizip" without matching arbitrary distant letters.
    let mut span = None;
    let upper = ordinal_upper(name).chars().collect::<Vec<_>>();
    for (start, first) in upper.iter().enumerate() {
        if *first != needle[0] {
            continue;
        }
        let mut i = start + 1;
        let mut valid = true;
        for ch in &needle[1..] {
            let end = (i + 5).min(upper.len());
            if let Some(n) = upper[i..end].iter().position(|c| c == ch) {
                i += n + 1;
            } else {
                valid = false;
                break;
            }
        }
        if valid && i - start <= needle.len() * 2 + 2 {
            let score = (i - start - needle.len(), start);
            if span.is_none_or(|s| score < s) {
                span = Some(score);
            }
        }
    }
    let (skips, pos) = span?;
    if skips == 0 {
        return None;
    }
    Some(Hit {
        rank: (9, skips, pos),
        item,
        kind: "subsequence",
        suggestion: None,
    })
}

// Fetch a limited front window, not a global sort of potentially millions of
// names. Later pages retain the same ordered rowids, even across the boundary.
pub(super) fn fetch(
    db: &Connection,
    plan: &SearchPlan,
    offset: usize,
    limit: usize,
) -> Result<Vec<Entry>> {
    fetch_ordered(db, plan, offset, limit, None, false)
}

pub(super) fn fetch_page(
    db: &Connection,
    plan: &SearchPlan,
    request: &Request,
    limit: usize,
) -> Result<Vec<Entry>> {
    fetch_ordered(
        db,
        plan,
        request.offset,
        limit,
        request.order,
        request.descending,
    )
}

fn fetch_ordered(
    db: &Connection,
    plan: &SearchPlan,
    offset: usize,
    limit: usize,
    order: Option<ResultOrder>,
    descending: bool,
) -> Result<Vec<Entry>> {
    // Sort just the keys before LIMIT, then join the full path for one page.
    // All expressions are static and no user text is interpolated.
    let id = plan.id;
    let mut table = plan.table;
    let (inner, outer) = if let Some(order) = order {
        if table == "postings" {
            table = "postings CROSS JOIN items i ON i.id=postings.rowid";
        }
        let dir = if descending { "DESC" } else { "ASC" };
        let keys = |source: &str, tie: &str| {
            let column = match order {
                ResultOrder::Name => "name COLLATE NOCASE",
                ResultOrder::Size => "size",
                ResultOrder::Modified => "modified",
                // Keep folders ahead of files with no suffix. Order the
                // complete result set before LIMIT, not only the visible page.
                ResultOrder::Type => {
                    return format!(
                        "{source}.folder DESC, {source}.extension {dir}, {source}.name COLLATE NOCASE, {tie}"
                    );
                }
            };
            format!("{source}.{column} {dir}, {tie}")
        };
        (keys("i", id), keys("e", "h.hit"))
    } else {
        (id.to_owned(), "h.hit".to_owned())
    };
    let sql = format!(
        "SELECT e.name,d.path,e.folder,e.size,e.modified,e.extension,e.attributes
        FROM (SELECT {id} AS hit FROM {table}{filter} ORDER BY {inner} LIMIT ? OFFSET ?) h
        JOIN items e ON e.id=h.hit JOIN dirs d ON d.id=e.dir ORDER BY {outer}",
        filter = plan.filter
    );
    let mut args = plan.arguments.clone();
    args.push((limit as i64).into());
    args.push((offset as i64).into());
    let mut stmt = db.prepare_cached(&sql).map_err(db_error)?;
    let rows = stmt
        .query_map(params_from_iter(args.iter()), |row| {
            let name: String = row.get(0)?;
            let parent: String = row.get(1)?;
            Ok(Entry {
                path: child_path(&parent, &name),
                name,
                is_dir: row.get(2)?,
                size: row.get(3)?,
                modified: row.get(4)?,
                extension: row.get::<_, String>(5)?.to_lowercase(),
                attributes: row.get(6)?,
            })
        })
        .map_err(db_error)?;
    rows.collect::<rusqlite::Result<Vec<_>>>().map_err(db_error)
}

pub(super) fn count(db: &Connection, plan: &SearchPlan) -> Result<usize> {
    let sql = format!("SELECT count(*) FROM {}{}", plan.table, plan.filter);
    db.prepare_cached(&sql)
        .and_then(|mut q| q.query_row(params_from_iter(plan.arguments.iter()), |r| r.get(0)))
        .map_err(db_error)
}

// A complete reading can be late in a large posting list. Promote those
// rowids globally and remove the same IDs on every subsequent page.
fn priority(db: &Connection, plan: &SearchPlan, word: &str) -> Result<Vec<i64>> {
    let mut exact = plan.clone();
    let mut tokens = pack_tokens(word);
    tokens.push('\u{2}');
    let Some(Param::Text(token)) = exact.arguments.last_mut() else {
        return Ok(vec![]);
    };
    *token = format!("^\"{tokens}\"");
    let sql = format!(
        "SELECT {} FROM {}{} ORDER BY {} LIMIT 80",
        exact.id, exact.table, exact.filter, exact.id
    );
    let mut stmt = db.prepare_cached(&sql).map_err(db_error)?;
    let rows = stmt
        .query_map(params_from_iter(exact.arguments.iter()), |r| r.get(0))
        .map_err(db_error)?;
    rows.collect::<rusqlite::Result<Vec<_>>>().map_err(db_error)
}

fn ranked(
    db: &Connection,
    plan: &SearchPlan,
    word: &str,
    offset: usize,
    take: usize,
    preferred: &[i64],
) -> Result<Vec<Hit>> {
    let mut found = Vec::new();
    let placeholders = vec!["?"; preferred.len()].join(",");
    let mut rest = plan.clone();
    if !preferred.is_empty() {
        let chosen: Vec<Param> = preferred.iter().copied().map(Param::Integer).collect();
        if offset < FRONT {
            let p = SearchPlan {
                table: "items i",
                id: "i.id",
                filter: format!(" WHERE i.id IN ({placeholders})"),
                arguments: chosen.clone(),
            };
            found = fetch(db, &p, 0, preferred.len())?;
        }
        rest.filter
            .push_str(&format!(" AND {} NOT IN ({placeholders})", plan.id));
        rest.arguments.extend(chosen);
    }
    let start = if offset < FRONT {
        0
    } else {
        offset - preferred.len()
    };
    let need = if offset < FRONT {
        FRONT.max(offset + take) - found.len()
    } else {
        take
    };
    found.extend(fetch(db, &rest, start, need)?);
    let mut hits: Vec<_> = found
        .into_iter()
        .map(|item| pronunciation(item, word))
        .collect();
    if offset < FRONT {
        let front = hits.len().min(FRONT);
        hits[..front].sort_by_key(|hit| hit.rank);
        hits.drain(..offset.min(hits.len()));
    }
    hits.truncate(take);
    Ok(hits)
}

fn pinyin_plan(
    db: &Connection,
    terms: &SearchTerms,
    request: &Request,
    scope: &Option<SearchScope>,
    word: &str,
) -> Result<SearchPlan> {
    let mut terms = terms.clone();
    terms.words.clear();
    let mut plan = SearchPlan::new(terms, request, scope.clone());
    plan.table = if SearchPlan::uses_root(request, scope.as_ref()) {
        "phonetics CROSS JOIN items i ON i.id=phonetics.rowid CROSS JOIN dirs s ON s.id=i.dir"
    } else {
        "phonetics CROSS JOIN items i ON i.id=phonetics.rowid"
    };
    plan.id = "phonetics.rowid";
    // Keep the last parameter reserved for priority()'s exact phrase.
    plan.narrow_drives(db, request)?;
    if plan.filter.trim() == "WHERE" {
        plan.filter = " WHERE phonetics MATCH ?".into();
    } else {
        plan.filter.push_str(" AND phonetics MATCH ?");
    }
    plan.arguments.push(phrase(word).into());
    Ok(plan)
}

fn fuzzy(db: &Connection, plan: &SearchPlan, word: &str) -> Result<(Vec<Hit>, bool)> {
    // One edited letter leaves at least one of two disjoint end anchors
    // intact. For a gap near the middle, try the pair of anchors first.
    // Split on Unicode scalar boundaries, including Chinese filenames.
    let needle = word.chars().collect::<Vec<_>>();
    let len = needle.len();
    let n = ((len - 1) / 2).clamp(2, 8);
    let start = phrase(&needle[..n].iter().collect::<String>());
    let end = phrase(&needle[len - n..].iter().collect::<String>());
    let mut queries = vec![format!("{start} AND {end}")];
    let mut letters = needle.clone();
    letters.sort_unstable();
    letters.dedup();
    if letters.len() >= 3 {
        let near = letters
            .into_iter()
            .map(|ch| phrase(&ch.to_string()))
            .collect::<Vec<_>>()
            .join(" ");
        queries.push(format!("NEAR({near}, {})", 4 * len + 1));
    }
    queries.push(format!("{start} OR {end}"));
    let mut found = Vec::new();
    let mut seen = HashSet::new();
    let mut partial = false;
    for (i, expr) in queries.into_iter().enumerate() {
        // Prefer names with a strong anchor. Do not keep walking a common
        // suffix like "ip" after finding good matches in the compact pass.
        if i > 0 && !found.is_empty() {
            break;
        }
        let mut alt = plan.clone();
        let Some(Param::Text(packed)) = alt.arguments.first_mut() else {
            break;
        };
        // Change only the positive token. Retain every exclusion and bound.
        *packed = packed.replacen(&phrase(word), &format!("({expr})"), 1);
        let rows = fetch(db, &alt, 0, CANDIDATES + 1)?;
        partial |= rows.len() > CANDIDATES;
        for item in rows.into_iter().take(CANDIDATES) {
            if !seen.insert(item.path.clone()) {
                continue;
            }
            if let Some(hit) = loose(item, &needle) {
                found.push(hit);
            }
        }
        if found.len() > SUGGESTIONS {
            break;
        }
    }
    found.sort_by_key(|hit| hit.rank);
    partial |= found.len() > SUGGESTIONS;
    found.truncate(SUGGESTIONS);
    Ok((found, partial))
}

pub(super) fn pinyin_page(
    db: &Connection,
    terms: SearchTerms,
    request: &Request,
    limit: usize,
    scope: Option<SearchScope>,
) -> Result<SearchPage> {
    let word = terms.words[0].to_ascii_uppercase();
    if !has_spelling(db)? {
        return Ok(SearchPage {
            items: vec![],
            has_more: false,
            count: request.include_count.then_some(0),
            can_suggest: false,
            scope_covered: true,
            matches: Matches::default(),
        });
    }
    let plan = pinyin_plan(db, &terms, request, &scope, &word)?;
    let mut items = if request.order.is_some() {
        fetch_page(db, &plan, request, limit + 1)?
    } else {
        let preferred = priority(db, &plan, &word)?;
        ranked(db, &plan, &word, request.offset, limit + 1, &preferred)?
            .into_iter()
            .map(|h| h.item)
            .collect()
    };
    let has_more = items.len() > limit;
    items.truncate(limit);
    let total = if request.include_count {
        Some(count(db, &plan)? as u64)
    } else {
        None
    };
    Ok(SearchPage {
        can_suggest: false,
        scope_covered: true,
        has_more,
        count: total,
        matches: Matches {
            kinds: vec!["pinyin"; items.len()],
            ..Default::default()
        },
        items,
    })
}

pub(super) fn fuzzy_page(
    db: &Connection,
    plan: &SearchPlan,
    word: &str,
    request: &Request,
    limit: usize,
) -> Result<SearchPage> {
    let (mut hits, partial) = fuzzy(db, plan, word)?;
    let capped = partial || hits.len() > limit;
    hits.truncate(limit);
    if let Some(order) = request.order {
        hits.sort_by(|a, b| {
            let c = match order {
                ResultOrder::Name => a
                    .item
                    .name
                    .to_ascii_lowercase()
                    .cmp(&b.item.name.to_ascii_lowercase()),
                ResultOrder::Size => a.item.size.cmp(&b.item.size),
                ResultOrder::Modified => a.item.modified.cmp(&b.item.modified),
                ResultOrder::Type => {
                    let ext = a.item.extension.cmp(&b.item.extension);
                    return b
                        .item
                        .is_dir
                        .cmp(&a.item.is_dir)
                        .then(if request.descending {
                            ext.reverse()
                        } else {
                            ext
                        })
                        .then_with(|| {
                            a.item
                                .name
                                .to_ascii_lowercase()
                                .cmp(&b.item.name.to_ascii_lowercase())
                        });
                }
            };
            if request.descending { c.reverse() } else { c }
        });
    }
    let matches = Matches {
        partial: capped,
        suggestion: hits.iter().find_map(|v| v.suggestion.clone()),
        kinds: hits.iter().map(|v| v.kind).collect(),
    };
    // Close matches form a single bounded list, never an extra literal page.
    Ok(SearchPage {
        can_suggest: false,
        scope_covered: true,
        has_more: false,
        count: request.include_count.then_some(hits.len() as u64),
        items: hits.into_iter().map(|h| h.item).collect(),
        matches,
    })
}
