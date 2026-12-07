//! SQLite store: notes, heading-level passages (FTS5, BM25) and resolved links.
//! The database lives outside the vault. Only changed notes are re-read.

use crate::{build_edges, check_cache_outside_vault, chunk_note, extract_links, scan_files, tokenize};
use rusqlite::{params, Connection};
use std::collections::HashMap;
use std::path::Path;

const CHUNK_CHARS: usize = 1200;

pub struct Store {
    conn: Connection,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Passage {
    pub note_id: String,
    pub heading: String,
    pub text: String,
    pub score: f64,
    pub links_to: Vec<String>,
    pub linked_from: Vec<String>,
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct SyncStats {
    pub added_or_changed: usize,
    pub removed: usize,
    pub total: usize,
}

impl SyncStats {
    pub fn changed(&self) -> bool {
        self.added_or_changed > 0 || self.removed > 0
    }
}

fn err<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

impl Store {
    pub fn open(path: &Path) -> Result<Store, String> {
        if let Some(p) = path.parent() {
            std::fs::create_dir_all(p).map_err(err)?;
        }
        let conn = Connection::open(path).map_err(err)?;
        let _ = conn.pragma_update(None, "journal_mode", "WAL");
        let _ = conn.pragma_update(None, "synchronous", "NORMAL");
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS notes(
                id TEXT PRIMARY KEY, mtime_ms INTEGER NOT NULL, size INTEGER NOT NULL, links TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS edges(
                from_id TEXT NOT NULL, to_id TEXT NOT NULL, resolved INTEGER NOT NULL);
             CREATE INDEX IF NOT EXISTS edges_from ON edges(from_id);
             CREATE INDEX IF NOT EXISTS edges_to ON edges(to_id);
             CREATE VIRTUAL TABLE IF NOT EXISTS passages USING fts5(
                title, heading, body, note_id UNINDEXED, tokenize='porter unicode61');",
        )
        .map_err(|e| format!("sqlite init failed (FTS5 missing?): {e}"))?;
        Ok(Store { conn })
    }

    /// Bring the index in line with the vault. Unchanged notes (same mtime and
    /// size) are not re-read. Runs in one transaction.
    pub fn sync(&mut self, vault: &Path) -> Result<SyncStats, String> {
        if !vault.is_dir() {
            return Err(format!("Vault not found: {}", vault.display()));
        }
        let files = scan_files(vault);
        let known: HashMap<String, (i64, i64)> = {
            let mut st = self.conn.prepare("SELECT id, mtime_ms, size FROM notes").map_err(err)?;
            let rows = st
                .query_map([], |r| Ok((r.get::<_, String>(0)?, (r.get::<_, i64>(1)?, r.get::<_, i64>(2)?))))
                .map_err(err)?;
            rows.filter_map(|r| r.ok()).collect()
        };
        let mut stats = SyncStats { total: files.len(), ..Default::default() };
        let tx = self.conn.transaction().map_err(err)?;
        let present: std::collections::HashSet<&str> = files.iter().map(|f| f.0.as_str()).collect();
        for id in known.keys() {
            if !present.contains(id.as_str()) {
                tx.execute("DELETE FROM notes WHERE id=?1", params![id]).map_err(err)?;
                tx.execute("DELETE FROM passages WHERE note_id=?1", params![id]).map_err(err)?;
                stats.removed += 1;
            }
        }
        for (id, path, mtime_ms, size) in &files {
            let (m, s) = (*mtime_ms as i64, *size as i64);
            if known.get(id) == Some(&(m, s)) {
                continue;
            }
            let text = std::fs::read(path).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
            let links = extract_links(&text);
            tx.execute("DELETE FROM passages WHERE note_id=?1", params![id]).map_err(err)?;
            let title = id.rsplit('/').next().unwrap_or(id).trim_end_matches(".md").to_string();
            let chunks = chunk_note(&text, CHUNK_CHARS);
            if chunks.is_empty() {
                // title-only note still findable by name
                tx.execute(
                    "INSERT INTO passages(title, heading, body, note_id) VALUES (?1,'','',?2)",
                    params![title, id],
                )
                .map_err(err)?;
            }
            for (h, body) in chunks {
                tx.execute(
                    "INSERT INTO passages(title, heading, body, note_id) VALUES (?1,?2,?3,?4)",
                    params![title, h, body, id],
                )
                .map_err(err)?;
            }
            tx.execute(
                "INSERT OR REPLACE INTO notes(id, mtime_ms, size, links) VALUES (?1,?2,?3,?4)",
                params![id, m, s, serde_json::to_string(&links).unwrap()],
            )
            .map_err(err)?;
            stats.added_or_changed += 1;
        }
        if stats.changed() {
            let list: Vec<(String, Vec<String>)> = {
                let mut st = tx.prepare("SELECT id, links FROM notes ORDER BY id").map_err(err)?;
                let rows = st
                    .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
                    .map_err(err)?;
                rows.filter_map(|r| r.ok())
                    .map(|(id, l)| (id, serde_json::from_str(&l).unwrap_or_default()))
                    .collect()
            };
            tx.execute("DELETE FROM edges", []).map_err(err)?;
            for e in build_edges(&list) {
                tx.execute(
                    "INSERT INTO edges(from_id, to_id, resolved) VALUES (?1,?2,?3)",
                    params![e.from, e.to, e.resolved as i64],
                )
                .map_err(err)?;
            }
        }
        tx.commit().map_err(err)?;
        Ok(stats)
    }

    pub fn note_count(&self) -> usize {
        self.conn.query_row("SELECT count(*) FROM notes", [], |r| r.get::<_, i64>(0)).unwrap_or(0) as usize
    }

    pub fn edge_counts(&self) -> (usize, usize) {
        let t = self.conn.query_row("SELECT count(*) FROM edges", [], |r| r.get::<_, i64>(0)).unwrap_or(0);
        let u = self.conn.query_row("SELECT count(*) FROM edges WHERE resolved=0", [], |r| r.get::<_, i64>(0)).unwrap_or(0);
        (t as usize, u as usize)
    }

    pub fn note_ids(&self) -> Vec<String> {
        let mut st = self.conn.prepare("SELECT id FROM notes ORDER BY id").unwrap();
        st.query_map([], |r| r.get::<_, String>(0)).unwrap().filter_map(|r| r.ok()).collect()
    }

    fn links_of(&self, id: &str) -> (Vec<String>, Vec<String>) {
        let mut a = self.conn.prepare("SELECT to_id FROM edges WHERE from_id=?1 ORDER BY to_id").unwrap();
        let to: Vec<String> = a.query_map(params![id], |r| r.get(0)).unwrap().filter_map(|r| r.ok()).collect();
        let mut b = self.conn.prepare("SELECT from_id FROM edges WHERE to_id=?1 AND resolved=1 ORDER BY from_id").unwrap();
        let from: Vec<String> = b.query_map(params![id], |r| r.get(0)).unwrap().filter_map(|r| r.ok()).collect();
        (to, from)
    }

    /// Ranked passages (BM25, title and heading weighted), at most 2 per note,
    /// `limit` passages in total. Empty or punctuation-only query returns nothing.
    pub fn search(&self, q: &str, limit: usize) -> Result<Vec<Passage>, String> {
        let mut seen = std::collections::HashSet::new();
        let toks: Vec<String> = tokenize(q).into_iter().filter(|t| seen.insert(t.clone())).collect();
        if toks.is_empty() {
            return Ok(vec![]);
        }
        let m = toks.iter().map(|t| format!("\"{}\"", t.replace('"', ""))).collect::<Vec<_>>().join(" OR ");
        let mut st = self
            .conn
            .prepare(
                "SELECT note_id, heading, body, bm25(passages, 6.0, 3.0, 1.0) AS s
                 FROM passages WHERE passages MATCH ?1 ORDER BY s LIMIT ?2",
            )
            .map_err(err)?;
        let rows = st
            .query_map(params![m, (limit * 6) as i64], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, f64>(3)?))
            })
            .map_err(err)?;
        let mut per_note: HashMap<String, usize> = HashMap::new();
        let mut out = Vec::new();
        for r in rows {
            let (note_id, heading, text, s) = r.map_err(err)?;
            let c = per_note.entry(note_id.clone()).or_insert(0);
            if *c >= 2 {
                continue;
            }
            *c += 1;
            let (links_to, linked_from) = self.links_of(&note_id);
            out.push(Passage { note_id, heading, text, score: -s, links_to, linked_from });
            if out.len() >= limit {
                break;
            }
        }
        Ok(out)
    }

    pub fn orphans(&self) -> Vec<String> {
        let mut st = self
            .conn
            .prepare(
                "SELECT id FROM notes WHERE id NOT IN (SELECT from_id FROM edges)
                 AND id NOT IN (SELECT to_id FROM edges WHERE resolved=1) ORDER BY id",
            )
            .unwrap();
        st.query_map([], |r| r.get::<_, String>(0)).unwrap().filter_map(|r| r.ok()).collect()
    }

    /// Link names pointing to no note (media and template-looking names skipped).
    pub fn gaps(&self) -> Vec<String> {
        let mut st = self.conn.prepare("SELECT DISTINCT to_id FROM edges WHERE resolved=0 ORDER BY to_id").unwrap();
        let all: Vec<String> = st.query_map([], |r| r.get(0)).unwrap().filter_map(|r| r.ok()).collect();
        let skip_ext = [".png", ".jpg", ".jpeg", ".gif", ".webp", ".pdf", ".mp3", ".ogg", ".mp4", ".base", ".canvas"];
        all.into_iter()
            .filter(|t| {
                let l = t.to_lowercase();
                !skip_ext.iter().any(|x| l.ends_with(x)) && !t.contains(['$', '{', '}', '=', '"'])
            })
            .collect()
    }

    /// Notes not edited for more than `days` days, as (id, age in days).
    pub fn stale(&self, now_ms: u128, days: u128) -> Vec<(String, u128)> {
        let mut st = self.conn.prepare("SELECT id, mtime_ms FROM notes ORDER BY id").unwrap();
        let rows: Vec<(String, i64)> =
            st.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().filter_map(|r| r.ok()).collect();
        rows.into_iter()
            .filter_map(|(id, m)| {
                let m = m as u128;
                if m == 0 || now_ms < m {
                    return None;
                }
                let age = (now_ms - m) / 86_400_000;
                (age > days).then_some((id, age))
            })
            .collect()
    }
}

/// Open the store for a vault, refusing a database path inside the vault.
pub fn open_for(vault: &Path, db: &Path) -> Result<Store, String> {
    check_cache_outside_vault(vault, db)?;
    Store::open(db)
}

pub fn format_passages(ps: &[Passage]) -> String {
    let mut out = String::new();
    for (i, p) in ps.iter().enumerate() {
        let loc = if p.heading.is_empty() { p.note_id.clone() } else { format!("{} > {}", p.note_id, p.heading) };
        out.push_str(&format!("{}. [{}] (score {:.2})\n{}\n", i + 1, loc, p.score, p.text));
        if !p.links_to.is_empty() {
            out.push_str(&format!("   links to: {}\n", p.links_to.join(", ")));
        }
        if !p.linked_from.is_empty() {
            out.push_str(&format!("   linked from: {}\n", p.linked_from.join(", ")));
        }
        out.push('\n');
    }
    let mut notes: Vec<&str> = Vec::new();
    for p in ps {
        if !notes.contains(&p.note_id.as_str()) {
            notes.push(&p.note_id);
        }
    }
    out.push_str(&format!("Sources used: {}", notes.join(", ")));
    out
}
