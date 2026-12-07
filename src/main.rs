use clap::Parser;
use graph_rag::store::{format_passages, open_for};
use graph_rag::cache_file_for;
use std::path::PathBuf;

#[derive(Parser, Debug)]
#[command(name = "graph-rag", version, about = "Graph memory for coding agents")]
struct Args {
    #[arg(value_name = "VAULT_PATH", help = "Path to vault root (only the 6 allowlisted folders are read)")]
    vault_path: PathBuf,
    #[arg(long, help = "SQLite index file (default: ~/.graphrag/index-<hash>.sqlite, outside the vault)")]
    db: Option<PathBuf>,
    #[arg(long, help = "Search note passages for this query")]
    query: Option<String>,
    #[arg(long, default_value_t = 5, help = "Max passages")]
    limit: usize,
}

fn run(args: Args) -> Result<(), String> {
    let db = args.db.clone().unwrap_or_else(|| cache_file_for(&args.vault_path));
    let mut store = open_for(&args.vault_path, &db)?;
    let stats = store.sync(&args.vault_path)?;
    let (links, unresolved) = store.edge_counts();
    println!("Notes: {}", store.note_count());
    println!("Links: {links} ({unresolved} unresolved)");
    println!("Index: {} ({} changed, {} removed)", db.display(), stats.added_or_changed, stats.removed);
    if let Some(q) = &args.query {
        let ps = store.search(q, args.limit)?;
        if ps.is_empty() {
            println!("No match for: {q}");
        } else {
            println!("{}", format_passages(&ps));
        }
    }
    Ok(())
}

fn main() {
    if let Err(e) = run(Args::parse()) {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}
