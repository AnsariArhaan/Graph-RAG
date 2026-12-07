use graph_rag::store::{format_passages, open_for, Store};
use graph_rag::{cache_file_for, vault_from_env};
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
    store: Option<Store>,
    checked: Option<Instant>,
}

#[derive(Clone, Default)]
struct GraphRagServer {
    state: Arc<Mutex<State>>,
}

impl GraphRagServer {
    /// Run `f` on an up-to-date store. Re-stats the vault at most every 2 seconds;
    /// unchanged notes are never re-read, so a call is a cheap stat walk plus an FTS query.
    fn with_store<T>(&self, force: bool, f: impl FnOnce(&Store) -> Result<T, String>) -> Result<T, String> {
        let vault = vault_from_env()?;
        let mut st = self.state.lock().map_err(|_| "state lock poisoned".to_string())?;
        if st.store.is_none() {
            st.store = Some(open_for(&vault, &cache_file_for(&vault))?);
            st.checked = None;
        }
        let recent = st.checked.map(|t| t.elapsed().as_secs_f32() < 2.0).unwrap_or(false);
        if force || !recent {
            st.store.as_mut().unwrap().sync(&vault)?;
            st.checked = Some(Instant::now());
        }
        f(st.store.as_ref().unwrap())
    }

    fn run_search(&self, p: QueryParams) -> String {
        let limit = p.limit.unwrap_or(5).clamp(1, 20);
        match self.with_store(false, |s| s.search(&p.q, limit)) {
            Err(e) => format!("Error: {e}"),
            Ok(ps) if ps.is_empty() => "No matching notes in the allowlisted vault folders.".to_string(),
            Ok(ps) => format_passages(&ps),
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
        match self.with_store(true, |s| Ok((s.note_count(), s.edge_counts().0))) {
            Ok((n, e)) => format!("Index ready: {n} notes, {e} links"),
            Err(e) => format!("Rebuild failed: {e}"),
        }
    }

    #[tool(description = "Stale detector - orphan notes (no links) and notes not edited for 90+ days")]
    async fn stale(&self) -> String {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
        match self.with_store(false, |s| Ok((s.orphans(), s.stale(now, 90)))) {
            Err(e) => format!("Error: {e}"),
            Ok((orphan, old)) => {
                if orphan.is_empty() && old.is_empty() {
                    return "Stale check done: no orphan or 90d+ old notes".to_string();
                }
                let old: Vec<String> = old.into_iter().map(|(id, d)| format!("{id} ({d}d old)")).collect();
                format!(
                    "Orphan (no links): {}\nStale (90d+ old): {}",
                    if orphan.is_empty() { "(none)".into() } else { orphan.join(", ") },
                    if old.is_empty() { "(none)".into() } else { old.join(", ") }
                )
            }
        }
    }

    #[tool(description = "Gap finder - links that point to notes that do not exist")]
    async fn gaps(&self) -> String {
        match self.with_store(false, |s| Ok(s.gaps())) {
            Err(e) => format!("Error: {e}"),
            Ok(g) if g.is_empty() => "Gap check done: no missing notes".to_string(),
            Ok(g) => format!("Missing notes (link exists, note does not): {}", g.join(", ")),
        }
    }

    #[tool(description = "List indexed source notes (only allowlisted folders)")]
    async fn sources(&self) -> String {
        match self.with_store(false, |s| Ok(s.note_ids())) {
            Err(e) => format!("Error: {e}"),
            Ok(ids) => format!("{} notes indexed\n{}", ids.len(), ids.join("\n")),
        }
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Warm the index at startup if the vault is configured; errors surface per call.
    let server = GraphRagServer::default();
    let _ = server.with_store(true, |_| Ok(()));
    let service = server.serve(stdio()).await?;
    service.waiting().await?;
    Ok(())
}
