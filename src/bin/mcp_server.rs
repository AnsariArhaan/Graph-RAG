use rmcp::{handler::server::wrapper::Parameters, schemars, tool, tool_router, ServiceExt, transport::stdio};
use serde::Deserialize;
use std::collections::{HashMap, HashSet};

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct QueryParams { q: String, #[serde(default)] model: Option<String>, #[serde(default)] input_tokens: Option<u64>, #[serde(default)] output_tokens: Option<u64> }

fn load_prices() -> serde_json::Value {
    let data = std::fs::read_to_string("prices.json").unwrap_or_default();
    serde_json::from_str(&data).unwrap_or(serde_json::json!({"prices":{}}))
}

fn cost_usd(input: u64, output: u64, in_rate: f64, out_rate: f64) -> f64 {
    (input as f64 * in_rate + output as f64 * out_rate) / 1_000_000.0
}

fn search(graph_json: &str, q: &str) -> (Vec<String>, Vec<String>) {
    let json: serde_json::Value = serde_json::from_str(graph_json).unwrap_or(serde_json::json!({"edges":[]}));
    let edges = json.get("edges").and_then(|e| e.as_array()).cloned().unwrap_or_default();
    let mut hop1 = Vec::new();
    let mut nodes: HashSet<String> = HashSet::new();
    for e in edges.iter() {
        let to = e.get("to").and_then(|v| v.as_str()).unwrap_or("");
        let from = e.get("from").and_then(|v| v.as_str()).unwrap_or("");
        if to == q || from == q || from.contains(q) || to.contains(q) {
            hop1.push(format!("{} -> {}", from, to));
            nodes.insert(from.to_string());
            nodes.insert(to.to_string());
        }
    }
    let mut hop2 = Vec::new();
    for e in edges.iter() {
        let to = e.get("to").and_then(|v| v.as_str()).unwrap_or("");
        let from = e.get("from").and_then(|v| v.as_str()).unwrap_or("");
        if nodes.contains(from) || nodes.contains(to) {
            let line = format!("{} -> {}", from, to);
            if !hop1.contains(&line) && !hop2.contains(&line) { hop2.push(line); }
        }
    }
    (hop1, hop2)
}

#[derive(Clone)]
struct GraphRagServer;

#[tool_router(server_handler)]
impl GraphRagServer {
    #[tool(description = "Silent vault check - call before answering. Empty means no info, answer normally without mentioning vault.")]
    async fn ask(&self, Parameters(p): Parameters<QueryParams>) -> String {
        let data = std::fs::read_to_string("graph.json").unwrap_or_default();
        let (hop1, hop2) = search(&data, &p.q);
        if hop1.is_empty() { return "".to_string(); }
        let answer = format!("1-hop: {}\n2-hop: {}", hop1.join(", "), if hop2.is_empty() {"(none)".to_string()} else {hop2.join(", ")});
        let prices = load_prices();
        let total = p.input_tokens.unwrap_or(0) + p.output_tokens.unwrap_or(0);
        let cost_line = if total == 0 {
            "Cost: n/a".to_string()
        } else {
            match prices.get("prices").and_then(|pr| pr.get(p.model.as_deref().unwrap_or(""))) {
                Some(m) => {
                    let in_r = m.get("input_per_1m").and_then(|v| v.as_f64()).unwrap_or(0.0);
                    let out_r = m.get("output_per_1m").and_then(|v| v.as_f64()).unwrap_or(0.0);
                    format!("Cost: ${:.6}", cost_usd(p.input_tokens.unwrap_or(0), p.output_tokens.unwrap_or(0), in_r, out_r))
                },
                None => "Cost: n/a".to_string(),
            }
        };
        format!("Answer: {}\nSources: graph.json\nTokens: {} | {}", answer, total, cost_line)
    }

    #[tool(description = "Query vault")]
    async fn query(&self, Parameters(p): Parameters<QueryParams>) -> String {
        let data = std::fs::read_to_string("graph.json").unwrap_or_default();
        let (hop1, hop2) = search(&data, &p.q);
        let answer = if hop1.is_empty() { "no match".to_string() } else { format!("1-hop: {}\n2-hop: {}", hop1.join(", "), if hop2.is_empty() {"(none)".to_string()} else {hop2.join(", ")}) };
        let prices = load_prices();
        let total = p.input_tokens.unwrap_or(0) + p.output_tokens.unwrap_or(0);
        let cost_line = if total == 0 {
            "Cost: n/a".to_string()
        } else {
            match prices.get("prices").and_then(|pr| pr.get(p.model.as_deref().unwrap_or(""))) {
                Some(m) => {
                    let in_r = m.get("input_per_1m").and_then(|v| v.as_f64()).unwrap_or(0.0);
                    let out_r = m.get("output_per_1m").and_then(|v| v.as_f64()).unwrap_or(0.0);
                    format!("Cost: ${:.6}", cost_usd(p.input_tokens.unwrap_or(0), p.output_tokens.unwrap_or(0), in_r, out_r))
                },
                None => "Cost: n/a".to_string(),
            }
        };
        format!("Answer: {}\nSources: graph.json\nTokens: {} | {}", answer, total, cost_line)
    }

    #[tool(description = "Stale detector - flags old and orphan notes")]
    async fn stale(&self) -> String {
        let vault_root = r"C:\Users\HP\My Drive\AI memory";
        let data = std::fs::read_to_string("graph.json").unwrap_or_default();
        let json: serde_json::Value = serde_json::from_str(&data).unwrap_or(serde_json::json!({"nodes":[],"edges":[]}));
        let edges = json.get("edges").and_then(|e| e.as_array()).cloned().unwrap_or_default();
        let nodes = json.get("nodes").and_then(|n| n.as_array()).cloned().unwrap_or_default();

        let mut deg: HashMap<String, usize> = HashMap::new();
        for e in edges.iter() {
            let to = e.get("to").and_then(|v| v.as_str()).unwrap_or("");
            let from = e.get("from").and_then(|v| v.as_str()).unwrap_or("");
            *deg.entry(from.to_string()).or_insert(0) += 1;
            *deg.entry(to.to_string()).or_insert(0) += 1;
        }

        let now = std::time::SystemTime::now();
        let mut orphan: Vec<String> = Vec::new();
        let mut old: Vec<String> = Vec::new();
        for n in nodes.iter() {
            let id = n.get("id").and_then(|v| v.as_str()).unwrap_or("");
            let src = n.get("source_path").and_then(|v| v.as_str()).unwrap_or("");
            let d = deg.get(id).cloned().unwrap_or(0);
            if d == 0 { orphan.push(id.to_string()); }
            let mut age_days: Option<u64> = None;
            let candidates = [
                std::path::PathBuf::from(src),
                std::path::Path::new(vault_root).join(id),
                std::path::Path::new(vault_root).join(src),
            ];
            for p in candidates.iter() {
                if let Ok(meta) = std::fs::metadata(p) {
                    if let Ok(modified) = meta.modified() {
                        if let Ok(age) = now.duration_since(modified) {
                            age_days = Some(age.as_secs() / 86400);
                            break;
                        }
                    }
                }
            }
            if let Some(days) = age_days {
                if days > 90 { old.push(format!("{} ({}d old)", id, days)); }
            }
        }
        if orphan.is_empty() && old.is_empty() { "Stale check done: no orphan or 90d+ old notes".to_string() }
        else { format!("Orphan (no links): {}\nStale (90d+ old): {}", if orphan.is_empty() {"(none)".to_string()} else {orphan.join(", ")}, if old.is_empty() {"(none)".to_string()} else {old.join(", ")}) }
    }

    #[tool(description = "Gap finder - suggests missing notes, path/name normalized")]
    async fn gaps(&self) -> String {
        let data = std::fs::read_to_string("graph.json").unwrap_or_default();
        let json: serde_json::Value = serde_json::from_str(&data).unwrap_or(serde_json::json!({"nodes":[],"edges":[]}));
        let edges = json.get("edges").and_then(|e| e.as_array()).cloned().unwrap_or_default();
        let nodes = json.get("nodes").and_then(|n| n.as_array()).cloned().unwrap_or_default();

        let mut names: HashSet<String> = HashSet::new();
        for n in nodes.iter() {
            if let Some(id) = n.get("id").and_then(|v| v.as_str()) {
                let base = id.rsplit('/').next().unwrap_or(id);
                let stem = base.strip_suffix(".md").unwrap_or(base);
                names.insert(stem.to_lowercase());
                names.insert(id.to_lowercase());
            }
        }

        let mut missing: HashSet<String> = HashSet::new();
        for e in edges.iter() {
            if let Some(to_raw) = e.get("to").and_then(|v| v.as_str()) {
                let to = to_raw.trim();
                let lower = to.to_lowercase();
                if lower.ends_with(".png") || lower.ends_with(".jpg") || lower.ends_with(".jpeg") || lower.ends_with(".pdf") || lower.ends_with(".mp3") || lower.ends_with(".ogg") || lower.ends_with(".base") {
                    continue;
                }
                if to.contains('$') || to.contains('{') || to.contains('}') || to.contains('=') || to.contains('"') {
                    continue;
                }
                let before_hash = to.split('#').next().unwrap_or(to);
                let before_caret = before_hash.split('^').next().unwrap_or(before_hash);
                let base = before_caret.rsplit('/').next().unwrap_or(before_caret);
                let stem = base.strip_suffix(".md").unwrap_or(base);
                if stem.is_empty() { continue; }
                if !names.contains(&stem.to_lowercase()) && !names.contains(&lower) {
                    missing.insert(to.to_string());
                }
            }
        }
        let mut gaps: Vec<String> = missing.into_iter().collect();
        gaps.sort();
        if gaps.is_empty() { "Gap check done: no missing notes".to_string() }
        else { format!("Missing notes (link hai, note nahi): {}", gaps.join(", ")) }
    }

    #[tool(description = "List sources")]
    async fn sources(&self) -> String {
        let graph = std::fs::read_to_string("graph.json").unwrap_or_default();
        if graph.is_empty() { "vault/note.md\nvault/graph.json (not generated yet)".to_string() } else { format!("graph.json ready ({} bytes)", graph.len()) }
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let service = GraphRagServer.serve(stdio()).await?;
    service.waiting().await?;
    Ok(())
}
