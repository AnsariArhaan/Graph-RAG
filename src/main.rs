use clap::Parser;
use graph_rag::{cache_file_for, format_hits, refresh, search};
use std::path::PathBuf;

#[derive(Parser, Debug)]
#[command(name = "graph-rag", version, about = "Graph memory for coding agents")]
struct Args {
    #[arg(value_name = "VAULT_PATH", help = "Path to vault root (only the 6 allowlisted folders are read)")]
    vault_path: PathBuf,
    #[arg(long, help = "Index cache file (default: ~/.graphrag/index-<hash>.json, outside the vault)")]
    cache: Option<PathBuf>,
    #[arg(long, help = "Search note text for this query")]
    query: Option<String>,
    #[arg(long, default_value_t = 5, help = "Max results")]
    limit: usize,
}

fn main() {
    let args = Args::parse();
    let cache = args.cache.clone().unwrap_or_else(|| cache_file_for(&args.vault_path));
    let (idx, changed) = match refresh(&args.vault_path, &cache) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("error: {e}");
            std::process::exit(1);
        }
    };
    println!("Notes: {}", idx.notes.len());
    println!("Links: {} ({} unresolved)", idx.edges.len(), idx.edges.iter().filter(|e| !e.resolved).count());
    println!("Index: {} ({})", cache.display(), if changed { "updated" } else { "unchanged" });
    if let Some(q) = &args.query {
        let hits = search(&idx, q, args.limit);
        if hits.is_empty() {
            println!("No match for: {q}");
        } else {
            println!("{}", format_hits(&hits));
        }
    }
}
