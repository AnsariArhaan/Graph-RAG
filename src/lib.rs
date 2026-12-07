//! Graph-RAG core: vault scan (allowlisted folders only), link resolution,
//! full-text (BM25) search over note text, and an on-disk index cache that
//! lives OUTSIDE the vault.

use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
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

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Note {
    /// Vault-relative path with forward slashes, e.g. `01_Projects/GraphRAG.md`.
    pub id: String,
    pub mtime_ms: u128,
    pub size: u64,
    pub text: String,
    /// Raw link targets as written, already cleaned of alias, #heading, ^block.
    pub links: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Edge {
    pub from: String,
    /// Resolved note id when the link target exists, else the raw link name.
    pub to: String,
    pub resolved: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Index {
    pub notes: Vec<Note>,
    pub edges: Vec<Edge>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Hit {
    pub id: String,
    pub score: f64,
    pub snippet: String,
    pub links_to: Vec<String>,
    pub linked_from: Vec<String>,
}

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
    cache_dir().join(format!("index-{:016x}.json", key))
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

/// Resolve raw link names to note ids. Matches full path (with or without .md)
/// first, then unique-or-first note stem, case-insensitive.
pub fn build_edges(notes: &[Note]) -> Vec<Edge> {
    let mut by_path: HashMap<String, String> = HashMap::new();
    let mut by_stem: HashMap<String, String> = HashMap::new();
    for n in notes {
        let lower = n.id.to_lowercase();
        by_path.insert(lower.trim_end_matches(".md").to_string(), n.id.clone());
        let stem = lower.rsplit('/').next().unwrap_or(&lower).trim_end_matches(".md").to_string();
        by_stem.entry(stem).or_insert_with(|| n.id.clone()); // notes sorted, so stable
    }
    let mut edges = Vec::new();
    for n in notes {
        let mut seen = HashSet::new();
        for l in &n.links {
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
                edges.push(Edge { from: n.id.clone(), to, resolved });
            }
        }
    }
    edges
}

pub fn load_cache(path: &Path) -> Option<Index> {
    let s = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&s).ok()
}

pub fn save_cache(path: &Path, idx: &Index) -> std::io::Result<()> {
    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_string(idx).expect("json"))?;
    std::fs::rename(&tmp, path)
}

/// Build (or incrementally refresh) the index. Unchanged files (same mtime and
/// size) reuse cached text; deleted files drop out. Returns (index, changed?).
pub fn refresh(vault: &Path, cache: &Path) -> Result<(Index, bool), String> {
    refresh_from(vault, cache, load_cache(cache))
}

/// Same as `refresh` but starts from an index already in memory.
pub fn refresh_from(vault: &Path, cache: &Path, old: Option<Index>) -> Result<(Index, bool), String> {
    check_cache_outside_vault(vault, cache)?;
    if !vault.is_dir() {
        return Err(format!("Vault not found: {}", vault.display()));
    }
    let files = scan_files(vault);
    let old_notes: HashMap<String, Note> = old
        .as_ref()
        .map(|i| i.notes.iter().map(|n| (n.id.clone(), n.clone())).collect())
        .unwrap_or_default();
    let mut changed = old.is_none() || old_notes.len() != files.len();
    let mut notes = Vec::with_capacity(files.len());
    for (id, path, mtime_ms, size) in files {
        if let Some(o) = old_notes.get(&id) {
            if o.mtime_ms == mtime_ms && o.size == size {
                notes.push(o.clone());
                continue;
            }
        }
        changed = true;
        let text = std::fs::read(&path)
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .unwrap_or_default();
        let links = extract_links(&text);
        notes.push(Note { id, mtime_ms, size, text, links });
    }
    if !changed {
        return Ok((old.unwrap(), false));
    }
    let edges = build_edges(&notes);
    let idx = Index { notes, edges };
    save_cache(cache, &idx).map_err(|e| format!("cache write failed: {e}"))?;
    Ok((idx, true))
}

pub fn tokenize(s: &str) -> Vec<String> {
    s.split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(|t| t.to_lowercase())
        .collect()
}

fn snippet_for(text: &str, terms: &HashSet<String>) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let mut best = (0usize, 0usize);
    for (i, l) in lines.iter().enumerate() {
        let toks: HashSet<String> = tokenize(l).into_iter().collect();
        let c = terms.iter().filter(|t| toks.contains(*t)).count();
        if c > best.1 {
            best = (i, c);
        }
    }
    if lines.is_empty() {
        return String::new();
    }
    let from = best.0.saturating_sub(1);
    let to = (best.0 + 2).min(lines.len());
    let s = lines[from..to].join("\n");
    if s.chars().count() > 400 {
        let cut: String = s.chars().take(400).collect();
        format!("{cut}...")
    } else {
        s
    }
}

/// BM25 over note text (title weighted by repeating it). Notes with no links
/// are searchable. Empty / stopword-only query returns nothing.
pub fn search(idx: &Index, q: &str, limit: usize) -> Vec<Hit> {
    let qt: Vec<String> = {
        let mut seen = HashSet::new();
        tokenize(q).into_iter().filter(|t| seen.insert(t.clone())).collect()
    };
    if qt.is_empty() || idx.notes.is_empty() {
        return vec![];
    }
    let docs: Vec<Vec<String>> = idx
        .notes
        .iter()
        .map(|n| {
            let title = n.id.rsplit('/').next().unwrap_or(&n.id).trim_end_matches(".md");
            let mut t = tokenize(&format!("{title} {title} {title} {}", n.text));
            t.extend(tokenize(&n.id));
            t
        })
        .collect();
    let n_docs = docs.len() as f64;
    let avg_len = docs.iter().map(|d| d.len()).sum::<usize>() as f64 / n_docs;
    let mut df: HashMap<&str, usize> = HashMap::new();
    for t in &qt {
        let c = docs.iter().filter(|d| d.iter().any(|w| w == t)).count();
        df.insert(t.as_str(), c);
    }
    let (k1, b) = (1.5f64, 0.75f64);
    let mut scored: Vec<(usize, f64)> = Vec::new();
    for (i, d) in docs.iter().enumerate() {
        let mut score = 0.0;
        for t in &qt {
            let tf = d.iter().filter(|w| *w == t).count() as f64;
            if tf == 0.0 {
                continue;
            }
            let n = df[t.as_str()] as f64;
            let idf = ((n_docs - n + 0.5) / (n + 0.5) + 1.0).ln();
            score += idf * tf * (k1 + 1.0) / (tf + k1 * (1.0 - b + b * d.len() as f64 / avg_len));
        }
        if score > 0.0 {
            scored.push((i, score));
        }
    }
    scored.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap().then(idx.notes[a.0].id.cmp(&idx.notes[b.0].id)));
    scored.truncate(limit);
    let terms: HashSet<String> = qt.into_iter().collect();
    scored
        .into_iter()
        .map(|(i, score)| {
            let n = &idx.notes[i];
            let mut links_to: Vec<String> = idx.edges.iter().filter(|e| e.from == n.id).map(|e| e.to.clone()).collect();
            let mut linked_from: Vec<String> = idx.edges.iter().filter(|e| e.to == n.id).map(|e| e.from.clone()).collect();
            links_to.sort();
            linked_from.sort();
            Hit { id: n.id.clone(), score, snippet: snippet_for(&n.text, &terms), links_to, linked_from }
        })
        .collect()
}

pub fn format_hits(hits: &[Hit]) -> String {
    let mut out = String::new();
    for (i, h) in hits.iter().enumerate() {
        out.push_str(&format!("{}. [{}] (score {:.2})\n{}\n", i + 1, h.id, h.score, h.snippet));
        if !h.links_to.is_empty() {
            out.push_str(&format!("   links to: {}\n", h.links_to.join(", ")));
        }
        if !h.linked_from.is_empty() {
            out.push_str(&format!("   linked from: {}\n", h.linked_from.join(", ")));
        }
        out.push('\n');
    }
    out.push_str(&format!(
        "Sources used: {}",
        hits.iter().map(|h| h.id.as_str()).collect::<Vec<_>>().join(", ")
    ));
    out
}

/// Notes with no edges in or out.
pub fn orphans(idx: &Index) -> Vec<String> {
    let mut deg: HashSet<&str> = HashSet::new();
    for e in &idx.edges {
        deg.insert(e.from.as_str());
        if e.resolved {
            deg.insert(e.to.as_str());
        }
    }
    idx.notes.iter().filter(|n| !deg.contains(n.id.as_str())).map(|n| n.id.clone()).collect()
}

/// Link names that point to no note (media and template-looking names skipped).
pub fn gaps(idx: &Index) -> Vec<String> {
    let mut missing: HashSet<String> = HashSet::new();
    for e in idx.edges.iter().filter(|e| !e.resolved) {
        let lower = e.to.to_lowercase();
        let skip_ext = [".png", ".jpg", ".jpeg", ".gif", ".webp", ".pdf", ".mp3", ".ogg", ".mp4", ".base", ".canvas"];
        if skip_ext.iter().any(|x| lower.ends_with(x)) {
            continue;
        }
        if e.to.contains(['$', '{', '}', '=', '"']) {
            continue;
        }
        missing.insert(e.to.clone());
    }
    let mut v: Vec<String> = missing.into_iter().collect();
    v.sort();
    v
}

/// Notes untouched for more than `days`.
pub fn stale(idx: &Index, now_ms: u128, days: u128) -> Vec<(String, u128)> {
    let mut v = Vec::new();
    for n in &idx.notes {
        if n.mtime_ms == 0 || now_ms < n.mtime_ms {
            continue;
        }
        let age = (now_ms - n.mtime_ms) / 86_400_000;
        if age > days {
            v.push((n.id.clone(), age));
        }
    }
    v
}
