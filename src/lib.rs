//! Graph-RAG core: vault scan (allowlisted folders only), link resolution,
//! heading-level passages in a SQLite FTS5 index (see `store`), and an on-disk index that
//! lives OUTSIDE the vault.

use regex::Regex;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
pub mod store;
use std::time::UNIX_EPOCH;
use walkdir::WalkDir;

/// Only these top-level vault folders are ever read. 04_People and anything
/// else (including .obsidian and other hidden dirs) are never scanned.
pub const ALLOWED_FOLDERS: [&str; 6] = [
    "00_System",
    "01_Projects",
    "02_Knowledge",
    "03_AI",
    "05_Decisions",
    "06_Research",
];

const MAX_NOTE_BYTES: u64 = 2 * 1024 * 1024;

pub fn is_hidden(name: &str) -> bool {
    name.starts_with('.')
}

/// Clean a raw `[[...]]` inner value: drop alias, #heading, ^block, `.md`, trim.
pub fn clean_link(raw: &str) -> String {
    let mut s = raw.split('|').next().unwrap_or("");
    s = s.split('#').next().unwrap_or("");
    s = s.split('^').next().unwrap_or("");
    let s = s.trim();
    let s = s.strip_suffix(".md").unwrap_or(s);
    s.trim().to_string()
}

pub fn extract_links(text: &str) -> Vec<String> {
    let re = Regex::new(r"\[\[([^\]]+)\]\]").expect("link regex");
    let mut out = Vec::new();
    for c in re.captures_iter(text) {
        let l = clean_link(c.get(1).map(|m| m.as_str()).unwrap_or(""));
        if !l.is_empty() {
            out.push(l);
        }
    }
    out
}

/// Where the cache lives. Never inside the vault.
pub fn cache_dir() -> PathBuf {
    if let Ok(v) = std::env::var("GRAPHRAG_CACHE") {
        if !v.trim().is_empty() {
            return PathBuf::from(v);
        }
    }
    let home = std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .unwrap_or_else(|_| ".".to_string());
    PathBuf::from(home).join(".graphrag")
}

/// Vault path comes only from GRAPHRAG_VAULT (no hardcoded machine path).
pub fn vault_from_env() -> Result<PathBuf, String> {
    match std::env::var("GRAPHRAG_VAULT") {
        Ok(v) if !v.trim().is_empty() => Ok(PathBuf::from(v)),
        _ => Err("GRAPHRAG_VAULT is not set. Set it to the vault root folder.".to_string()),
    }
}

/// Cache file for one vault, so two vaults never share an index.
pub fn cache_file_for(vault: &Path) -> PathBuf {
    let key: u64 = vault
        .to_string_lossy()
        .bytes()
        .fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3));
    cache_dir().join(format!("index-{:016x}.sqlite", key))
}

/// Refuse a cache path inside the vault (keeps notes untouched).
pub fn check_cache_outside_vault(vault: &Path, cache: &Path) -> Result<(), String> {
    let v = vault.canonicalize().unwrap_or_else(|_| vault.to_path_buf());
    let c_parent = cache.parent().unwrap_or(Path::new("."));
    let c = c_parent.canonicalize().unwrap_or_else(|_| c_parent.to_path_buf());
    if c.starts_with(&v) {
        Err(format!("cache path {} is inside the vault; refusing", cache.display()))
    } else {
        Ok(())
    }
}

/// Stat every allowed .md file (no reads). Returns (id, abs path, mtime_ms, size).
pub fn scan_files(vault: &Path) -> Vec<(String, PathBuf, u128, u64)> {
    let mut out = Vec::new();
    for folder in ALLOWED_FOLDERS {
        let root = vault.join(folder);
        if !root.is_dir() {
            continue;
        }
        let walker = WalkDir::new(&root).into_iter().filter_entry(|e| {
            e.depth() == 0 || !is_hidden(&e.file_name().to_string_lossy())
        });
        for entry in walker {
            let Ok(entry) = entry else { continue };
            if !entry.file_type().is_file() {
                continue;
            }
            let p = entry.path();
            let is_md = p
                .extension()
                .and_then(|s| s.to_str())
                .map(|s| s.eq_ignore_ascii_case("md"))
                .unwrap_or(false);
            if !is_md {
                continue;
            }
            let Ok(meta) = entry.metadata() else { continue };
            if meta.len() > MAX_NOTE_BYTES {
                continue;
            }
            let mtime_ms = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_millis())
                .unwrap_or(0);
            let rel = p.strip_prefix(vault).unwrap_or(p);
            let id = rel.to_string_lossy().replace('\\', "/");
            out.push((id, p.to_path_buf(), mtime_ms, meta.len()));
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

#[derive(Debug, Clone, PartialEq)]
pub struct Edge {
    pub from: String,
    /// Resolved note id when the link target exists, else the raw link name.
    pub to: String,
    pub resolved: bool,
}

/// Resolve raw link names to note ids. Matches full path (with or without .md)
/// first, then note stem, case-insensitive. `notes` is (id, raw links), sorted by id.
pub fn build_edges(notes: &[(String, Vec<String>)]) -> Vec<Edge> {
    let mut by_path: HashMap<String, String> = HashMap::new();
    let mut by_stem: HashMap<String, String> = HashMap::new();
    for (id, _) in notes {
        let lower = id.to_lowercase();
        by_path.insert(lower.trim_end_matches(".md").to_string(), id.clone());
        let stem = lower.rsplit('/').next().unwrap_or(&lower).trim_end_matches(".md").to_string();
        by_stem.entry(stem).or_insert_with(|| id.clone());
    }
    let mut edges = Vec::new();
    for (id, links) in notes {
        let mut seen = HashSet::new();
        for l in links {
            let key = l.to_lowercase();
            let key = key.trim_end_matches(".md");
            let target = by_path
                .get(key)
                .or_else(|| by_stem.get(key.rsplit('/').next().unwrap_or(key)));
            let (to, resolved) = match target {
                Some(t) => (t.clone(), true),
                None => (l.clone(), false),
            };
            if seen.insert(to.clone()) {
                edges.push(Edge { from: id.clone(), to, resolved });
            }
        }
    }
    edges
}

pub fn tokenize(s: &str) -> Vec<String> {
    s.split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(|t| t.to_lowercase())
        .collect()
}

/// Split a note into (heading, text) passages at markdown headings; very long
/// sections are split on blank lines into pieces of about `max_chars`.
pub fn chunk_note(text: &str, max_chars: usize) -> Vec<(String, String)> {
    let mut sections: Vec<(String, String)> = Vec::new();
    let mut heading = String::new();
    let mut buf = String::new();
    let mut in_fence = false;
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            in_fence = !in_fence;
        }
        let t = line.trim_start();
        let is_h = !in_fence && t.starts_with('#') && t.trim_start_matches('#').starts_with(' ');
        if is_h {
            if !buf.trim().is_empty() {
                sections.push((heading.clone(), buf.trim().to_string()));
            }
            heading = t.trim_start_matches('#').trim().to_string();
            buf.clear();
        } else {
            buf.push_str(line);
            buf.push('\n');
        }
    }
    if !buf.trim().is_empty() {
        sections.push((heading.clone(), buf.trim().to_string()));
    }
    let mut out = Vec::new();
    for (h, body) in sections {
        if body.chars().count() <= max_chars {
            out.push((h, body));
            continue;
        }
        let mut cur = String::new();
        for para in body.split("\n\n") {
            if !cur.is_empty() && cur.chars().count() + para.chars().count() > max_chars {
                out.push((h.clone(), cur.trim().to_string()));
                cur.clear();
            }
            cur.push_str(para);
            cur.push_str("\n\n");
        }
        if !cur.trim().is_empty() {
            out.push((h.clone(), cur.trim().to_string()));
        }
    }
    out
}
