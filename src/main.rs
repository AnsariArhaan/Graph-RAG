use clap::Parser;
use regex::Regex;
use serde::Serialize;
use std::fs;
use std::path::PathBuf;
use walkdir::WalkDir;

#[derive(Parser, Debug)]
#[command(name = "graph-rag", version, about = "Graph memory for coding agents")]
struct Args {
    #[arg(value_name = "VAULT_PATH", help = "Path to vault root")]
    vault_path: PathBuf,
    #[arg(long, default_value = "graph.json", help = "Output graph JSON path")]
    output: PathBuf,
    #[arg(long, help = "Find notes linked to this keyword")]
    query: Option<String>,
}

#[derive(Serialize, Debug)]
struct Node { id: String, source_path: String, links: Vec<String> }
#[derive(Serialize, Debug)]
struct Edge { from: String, to: String, source: String }
#[derive(Serialize, Debug)]
struct Graph { nodes: Vec<Node>, edges: Vec<Edge> }

fn main() {
    let args = Args::parse();
    let link_re = Regex::new(r"\[\[([^\]|]+)(?:\|[^\]]*)?\]\]").expect("bad regex");
    let mut nodes: Vec<Node> = Vec::new();
    let mut edges: Vec<Edge> = Vec::new();
    let mut file_count = 0;
    let mut link_count = 0;
    for entry in WalkDir::new(&args.vault_path) {
        let entry = match entry { Ok(e) => e, Err(_) => continue };
        if !entry.file_type().is_file() { continue; }
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()).map(|s| !s.eq_ignore_ascii_case("md")).unwrap_or(true) { continue; }
        file_count += 1;
        let content = fs::read_to_string(path).unwrap_or_default();
        let links: Vec<String> = link_re.captures_iter(&content).map(|c| c.get(1).unwrap().as_str().trim().to_string()).collect();
        link_count += links.len();
        let rel = path.strip_prefix(&args.vault_path).unwrap_or(path);
        let node_id = rel.to_string_lossy().replace('\\', "/");
        let source_path = path.display().to_string();
        for link in &links {
            edges.push(Edge { from: node_id.clone(), to: link.clone(), source: source_path.clone() });
        }
        nodes.push(Node { id: node_id, source_path, links });
    }
    let node_count = nodes.len();
    let edge_count = edges.len();
    let graph = Graph { nodes, edges };
    let json = serde_json::to_string_pretty(&graph).expect("json");
    fs::write(&args.output, json).expect("write graph.json");
    println!("Total .md files: {}", file_count);
    println!("Total [[links]]: {}", link_count);
    println!("Wrote {} nodes, {} edges to {}", node_count, edge_count, args.output.display());
    if let Some(query) = &args.query {
        println!("Related to {}:", query);
        for edge in &graph.edges {
            if &edge.to == query || edge.from.contains(query.as_str()) {
                println!("{} -> {} (Source: {})", edge.from, edge.to, edge.source);
            }
        }
    }
}
