use graph_rag::*;
use std::fs;
use std::path::{Path, PathBuf};

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("graphrag-test-{}-{}", name, std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, text).unwrap();
}

fn sample_vault(name: &str) -> PathBuf {
    let v = tmp(name);
    write(&v, "01_Projects/GraphRAG.md", "GraphRAG uses Rust. See [[Decision Rust|why rust]] and [[02_Knowledge/Memory#Persistent]].");
    write(&v, "05_Decisions/Decision Rust.md", "We chose Rust because RAM is tight and speed matters.");
    write(&v, "02_Knowledge/Memory.md", "Persistent memory means notes survive between sessions.");
    write(&v, "06_Research/Lonely.md", "Zebracorn research with no links at all.");
    write(&v, "04_People/Secret.md", "Zebracorn private person note, birthday and phone.");
    write(&v, ".obsidian/workspace.md", "Zebracorn obsidian internals");
    write(&v, "01_Projects/.hidden/x.md", "Zebracorn hidden dir");
    write(&v, "random/Other.md", "Zebracorn outside allowlist");
    write(&v, "01_Projects/Broken.md", "Links to [[Nonexistent Note]] and ![[pic.png]]");
    v
}

#[test]
fn clean_link_strips_alias_heading_block_ext() {
    assert_eq!(clean_link("Note|alias"), "Note");
    assert_eq!(clean_link("Note#Heading"), "Note");
    assert_eq!(clean_link("Note^abc123"), "Note");
    assert_eq!(clean_link("folder/Note.md#H|x"), "folder/Note");
    assert_eq!(extract_links("a [[X#h]] b [[Y|y]] ![[img.png]]"), vec!["X", "Y", "img.png"]);
}

#[test]
fn only_allowlisted_folders_are_read() {
    let v = sample_vault("allow");
    let cache = tmp("allow-cache").join("i.json");
    let (idx, _) = refresh(&v, &cache).unwrap();
    let ids: Vec<&str> = idx.notes.iter().map(|n| n.id.as_str()).collect();
    assert!(ids.contains(&"01_Projects/GraphRAG.md"));
    for bad in ["04_People/Secret.md", ".obsidian/workspace.md", "01_Projects/.hidden/x.md", "random/Other.md"] {
        assert!(!ids.contains(&bad), "{bad} must not be indexed");
    }
    // privacy: search must never return text from forbidden folders, and not the cache either
    let hits = search(&idx, "zebracorn", 20);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].id, "06_Research/Lonely.md");
    let cached = fs::read_to_string(&cache).unwrap();
    assert!(!cached.contains("birthday"));
}

#[test]
fn content_search_returns_passages_and_finds_unlinked_notes() {
    let v = sample_vault("search");
    let cache = tmp("search-cache").join("i.json");
    let (idx, _) = refresh(&v, &cache).unwrap();
    let hits = search(&idx, "why did we choose rust RAM", 3);
    assert_eq!(hits[0].id, "05_Decisions/Decision Rust.md");
    assert!(hits[0].snippet.contains("RAM is tight"));
    assert_eq!(hits[0].linked_from, vec!["01_Projects/GraphRAG.md"]);
    let lonely = search(&idx, "lonely", 3);
    assert_eq!(lonely[0].id, "06_Research/Lonely.md");
    assert!(search(&idx, "", 5).is_empty());
    assert!(search(&idx, "   ?!", 5).is_empty());
    assert!(search(&idx, "qqqqnotpresent", 5).is_empty());
}

#[test]
fn links_resolve_to_node_ids_including_path_and_heading_forms() {
    let v = sample_vault("links");
    let cache = tmp("links-cache").join("i.json");
    let (idx, _) = refresh(&v, &cache).unwrap();
    let from_proj: Vec<&Edge> = idx.edges.iter().filter(|e| e.from == "01_Projects/GraphRAG.md").collect();
    assert!(from_proj.iter().any(|e| e.to == "05_Decisions/Decision Rust.md" && e.resolved));
    assert!(from_proj.iter().any(|e| e.to == "02_Knowledge/Memory.md" && e.resolved));
    let g = gaps(&idx);
    assert_eq!(g, vec!["Nonexistent Note"]); // png embed skipped
    assert!(orphans(&idx).contains(&"06_Research/Lonely.md".to_string()));
}

#[test]
fn incremental_refresh_handles_edit_add_delete() {
    let v = sample_vault("incr");
    let cache = tmp("incr-cache").join("i.json");
    let (_, c1) = refresh(&v, &cache).unwrap();
    assert!(c1);
    let (_, c2) = refresh(&v, &cache).unwrap();
    assert!(!c2, "nothing changed, no rewrite");
    std::thread::sleep(std::time::Duration::from_millis(30));
    write(&v, "02_Knowledge/Memory.md", "Persistent memory now mentions pineapple and more text.");
    let (idx, c3) = refresh(&v, &cache).unwrap();
    assert!(c3);
    assert_eq!(search(&idx, "pineapple", 3)[0].id, "02_Knowledge/Memory.md");
    fs::remove_file(v.join("06_Research/Lonely.md")).unwrap();
    let (idx, c4) = refresh(&v, &cache).unwrap();
    assert!(c4);
    assert!(search(&idx, "lonely", 3).is_empty(), "deleted note must disappear");
    write(&v, "03_AI/New.md", "brand new quokka note");
    let (idx, _) = refresh(&v, &cache).unwrap();
    assert_eq!(search(&idx, "quokka", 3)[0].id, "03_AI/New.md");
}

#[test]
fn cache_inside_vault_is_refused() {
    let v = sample_vault("cachein");
    let bad = v.join("01_Projects").join("index.json");
    assert!(refresh(&v, &bad).is_err());
    assert!(!bad.exists());
}

#[test]
fn missing_vault_is_a_clean_error() {
    let cache = tmp("novault").join("i.json");
    assert!(refresh(Path::new("/definitely/not/here"), &cache).is_err());
}

#[test]
fn stale_flags_old_notes() {
    let v = sample_vault("stale");
    let cache = tmp("stale-cache").join("i.json");
    let (idx, _) = refresh(&v, &cache).unwrap();
    let now = idx.notes.iter().map(|n| n.mtime_ms).max().unwrap() + 200 * 86_400_000;
    assert_eq!(stale(&idx, now, 90).len(), idx.notes.len());
    assert!(stale(&idx, now - 199 * 86_400_000, 90).is_empty());
}

#[test]
fn speed_3000_notes_warm_refresh_is_fast() {
    let v = tmp("speed");
    for i in 0..3000 {
        write(&v, &format!("01_Projects/n{i}.md"), &format!("note {i} about topic{} [[n{}]] lorem ipsum dolor sit amet", i % 50, (i + 1) % 3000));
    }
    let cache = tmp("speed-cache").join("i.json");
    let (idx, _) = refresh(&v, &cache).unwrap();
    let t = std::time::Instant::now();
    let (idx2, changed) = refresh_from(&v, &cache, Some(idx)).unwrap();
    let warm = t.elapsed();
    assert!(!changed);
    let t = std::time::Instant::now();
    let hits = search(&idx2, "topic7 lorem", 5);
    let s = t.elapsed();
    println!("warm refresh {:?}, search {:?}", warm, s);
    assert_eq!(hits.len(), 5);
    assert!(warm.as_millis() < 1500 && s.as_millis() < 1500);
}
