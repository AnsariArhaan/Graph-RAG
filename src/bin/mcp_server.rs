use graph_rag::{cache_file_for, format_hits, gaps, orphans, refresh_from, search, stale, vault_from_env, Index};
use rmcp::{handler::server::wrapper::Parameters, schemars, tool, tool_router, transport::stdio, ServiceExt};
use serde::Deserialize;
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct QueryParams {
    /// Words to search for in note text and titles.
    q: String,
    /// Max notes to return (default 5, max 20).
    #[serde(default)]
    limit: Option<usize>,
}

#[derive(Default)]
struct State {
    idx: Option<Index>,
    checked: Option<Instant>,
}

#[derive(Clone, Default)]
struct GraphRagServer {
    state: Arc<Mutex<State>>,
}

impl GraphRagServer {
    /// Fresh index. Re-stats the vault at most every 2 seconds; unchanged files
    /// are never re-read, so a call is a cheap stat walk.
    fn index(&self, force: bool) -> Result<Index, String> {
        let vault = vault_from_env()?;
        let cache = cache_file_for(&vault);
        let mut st = self.state.lock().map_err(|_| "state lock poisoned".to_string())?;
        let recent = st.checked.map(|t| t.elapsed().as_secs_f32() < 2.0).unwrap_or(false);
        if !force && recent {
            if let Some(i) = &st.idx {
                return Ok(i.clone());
            }
        }
        let old = st.idx.take().or_else(|| graph_rag::load_cache(&cache));
        let (idx, _) = refresh_from(&vault, &cache, old)?;
        st.idx = Some(idx.clone());
        st.checked = Some(Instant::now());
        Ok(idx)
    }

    fn run_search(&self, p: QueryParams) -> String {
        let idx = match self.index(false) {
            Ok(i) => i,
            Err(e) => return format!("Error: {e}"),
        };
        let limit = p.limit.unwrap_or(5).clamp(1, 20);
        let hits = search(&idx, &p.q, limit);
        if hits.is_empty() {
            "No matching notes in the allowlisted vault folders.".to_string()
        } else {
            format_hits(&hits)
        }
    }
}

#[tool_router(server_handler)]
impl GraphRagServer {
    #[tool(description = "Search the user's vault notes (full text, ranked) and return matching passages with their note paths and linked notes. Call before answering questions about the user's projects, decisions or knowledge. When you use a result, name the note paths you used.")]
    async fn ask(&self, Parameters(p): Parameters<QueryParams>) -> String {
        self.run_search(p)
    }

    #[tool(description = "Same search as ask: ranked passages from vault notes with note paths and links")]
    async fn query(&self, Parameters(p): Parameters<QueryParams>) -> String {
        self.run_search(p)
    }

    #[tool(description = "Force a rescan of the vault now (also happens automatically when notes change)")]
    async fn rebuild(&self) -> String {
        match self.index(true) {
            Ok(i) => format!("Index ready: {} notes, {} links", i.notes.len(), i.edges.len()),
            Err(e) => format!("Rebuild failed: {e}"),
        }
    }

    #[tool(description = "Stale detector - orphan notes (no links) and notes not edited for 90+ days")]
    async fn stale(&self) -> String {
        let idx = match self.index(false) {
            Ok(i) => i,
            Err(e) => return format!("Error: {e}"),
        };
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
        let orphan = orphans(&idx);
        let old: Vec<String> = stale(&idx, now, 90).into_iter().map(|(id, d)| format!("{id} ({d}d old)")).collect();
        if orphan.is_empty() && old.is_empty() {
            return "Stale check done: no orphan or 90d+ old notes".to_string();
        }
        format!(
            "Orphan (no links): {}\nStale (90d+ old): {}",
            if orphan.is_empty() { "(none)".into() } else { orphan.join(", ") },
            if old.is_empty() { "(none)".into() } else { old.join(", ") }
        )
    }

    #[tool(description = "Gap finder - links that point to notes that do not exist")]
    async fn gaps(&self) -> String {
        let idx = match self.index(false) {
            Ok(i) => i,
            Err(e) => return format!("Error: {e}"),
        };
        let g = gaps(&idx);
        if g.is_empty() { "Gap check done: no missing notes".to_string() } else { format!("Missing notes (link exists, note does not): {}", g.join(", ")) }
    }

    #[tool(description = "List indexed source notes (only allowlisted folders)")]
    async fn sources(&self) -> String {
        match self.index(false) {
            Ok(i) => {
                let ids: Vec<&str> = i.notes.iter().map(|n| n.id.as_str()).collect();
                format!("{} notes indexed\n{}", ids.len(), ids.join("\n"))
            }
            Err(e) => format!("Error: {e}"),
        }
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Warm the index at startup if the vault is configured; errors surface per call.
    let server = GraphRagServer::default();
    let _ = server.index(true);
    let service = server.serve(stdio()).await?;
    service.waiting().await?;
    Ok(())
}
