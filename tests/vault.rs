use graph_rag::store::*;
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

fn store_for(v: &Path, name: &str) -> Store {
    open_for(v, &tmp(&format!("{name}-db")).join("i.sqlite")).unwrap()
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
fn chunking_splits_on_headings_and_long_sections() {
    let c = chunk_note("intro line\n# A\nalpha\n## B\nbeta\n```\n# not a heading\n```\n", 1200);
    let heads: Vec<&str> = c.iter().map(|x| x.0.as_str()).collect();
    assert_eq!(heads, vec!["", "A", "B"]);
    assert!(c[2].1.contains("# not a heading"));
    let long = format!("# L\n{}", vec!["para text here"; 200].join("\n\n"));
    assert!(chunk_note(&long, 300).len() > 5);
}

#[test]
fn only_allowlisted_folders_are_indexed_or_returned() {
    let v = sample_vault("allow");
    let mut s = store_for(&v, "allow");
    s.sync(&v).unwrap();
    let ids = s.note_ids();
    assert!(ids.contains(&"01_Projects/GraphRAG.md".to_string()));
    for bad in ["04_People/Secret.md", ".obsidian/workspace.md", "01_Projects/.hidden/x.md", "random/Other.md"] {
        assert!(!ids.contains(&bad.to_string()), "{bad} must not be indexed");
    }
    let hits = s.search("zebracorn", 20).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].note_id, "06_Research/Lonely.md");
    assert!(s.search("birthday", 20).unwrap().is_empty());
}

#[test]
fn search_returns_passage_with_heading_and_finds_unlinked_notes() {
    let v = sample_vault("search");
    write(&v, "01_Projects/Plan.md", "# Overview\nGeneral words.\n\n# Storage\nWe store passages in SQLite FTS5 with bm25 ranking.\n");
    let mut s = store_for(&v, "search");
    s.sync(&v).unwrap();
    let hits = s.search("why did we choose rust RAM", 3).unwrap();
    assert_eq!(hits[0].note_id, "05_Decisions/Decision Rust.md");
    assert!(hits[0].text.contains("RAM is tight"));
    assert_eq!(hits[0].linked_from, vec!["01_Projects/GraphRAG.md"]);
    let h = s.search("sqlite bm25 ranking", 3).unwrap();
    assert_eq!(h[0].note_id, "01_Projects/Plan.md");
    assert_eq!(h[0].heading, "Storage");
    assert!(!h[0].text.contains("General words"), "passage, not whole note");
    assert!(format_passages(&h).contains("01_Projects/Plan.md > Storage"));
    assert_eq!(s.search("lonely", 3).unwrap()[0].note_id, "06_Research/Lonely.md");
    assert!(s.search("", 5).unwrap().is_empty());
    assert!(s.search("   ?!", 5).unwrap().is_empty());
    assert!(s.search("qqqqnotpresent", 5).unwrap().is_empty());
    // FTS syntax in the query must not break or inject
    assert!(s.search("rust AND OR NOT \"quoted\" * (", 5).is_ok());
}

#[test]
fn links_resolve_to_node_ids_including_path_and_heading_forms() {
    let v = sample_vault("links");
    let mut s = store_for(&v, "links");
    s.sync(&v).unwrap();
    let h = s.search("graphrag uses rust", 3).unwrap();
    let p = h.iter().find(|p| p.note_id == "01_Projects/GraphRAG.md").unwrap();
    assert!(p.links_to.contains(&"05_Decisions/Decision Rust.md".to_string()));
    assert!(p.links_to.contains(&"02_Knowledge/Memory.md".to_string()));
    assert_eq!(s.gaps(), vec!["Nonexistent Note"]);
    assert!(s.orphans().contains(&"06_Research/Lonely.md".to_string()));
}

#[test]
fn incremental_sync_handles_edit_add_delete() {
    let v = sample_vault("incr");
    let mut s = store_for(&v, "incr");
    let a = s.sync(&v).unwrap();
    assert!(a.changed() && a.added_or_changed == 5);
    assert!(!s.sync(&v).unwrap().changed(), "nothing changed, nothing re-read");
    std::thread::sleep(std::time::Duration::from_millis(30));
    write(&v, "02_Knowledge/Memory.md", "Persistent memory now mentions pineapple and more text.");
    let b = s.sync(&v).unwrap();
    assert_eq!(b.added_or_changed, 1);
    assert_eq!(s.search("pineapple", 3).unwrap()[0].note_id, "02_Knowledge/Memory.md");
    assert!(s.search("survive between sessions", 3).unwrap().is_empty(), "old text gone");
    fs::remove_file(v.join("06_Research/Lonely.md")).unwrap();
    let c = s.sync(&v).unwrap();
    assert_eq!(c.removed, 1);
    assert!(s.search("lonely", 3).unwrap().is_empty(), "deleted note must disappear");
    write(&v, "03_AI/New.md", "brand new quokka note");
    s.sync(&v).unwrap();
    assert_eq!(s.search("quokka", 3).unwrap()[0].note_id, "03_AI/New.md");
}

#[test]
fn index_persists_across_opens() {
    let v = sample_vault("persist");
    let db = tmp("persist-db").join("i.sqlite");
    open_for(&v, &db).unwrap().sync(&v).unwrap();
    let mut s2 = open_for(&v, &db).unwrap();
    assert!(!s2.sync(&v).unwrap().changed());
    assert_eq!(s2.search("RAM tight", 1).unwrap()[0].note_id, "05_Decisions/Decision Rust.md");
}

#[test]
fn db_inside_vault_is_refused() {
    let v = sample_vault("dbin");
    let bad = v.join("01_Projects").join("index.sqlite");
    assert!(open_for(&v, &bad).is_err());
    assert!(!bad.exists());
}

#[test]
fn missing_vault_is_a_clean_error() {
    let mut s = Store::open(&tmp("novault").join("i.sqlite")).unwrap();
    assert!(s.sync(Path::new("/definitely/not/here")).is_err());
}

#[test]
fn stale_flags_old_notes() {
    let v = sample_vault("stale");
    let mut s = store_for(&v, "stale");
    s.sync(&v).unwrap();
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() + 200 * 86_400_000;
    assert_eq!(s.stale(now, 90).len(), s.note_count());
    assert!(s.stale(now - 199 * 86_400_000, 90).is_empty());
}

#[test]
fn speed_3000_notes() {
    let v = tmp("speed");
    for i in 0..3000 {
        write(&v, &format!("01_Projects/n{i}.md"), &format!("# Intro\nnote {i} about topic{} [[n{}]] lorem ipsum dolor sit amet\n# Detail\nmore words for note {i}", i % 50, (i + 1) % 3000));
    }
    let mut s = store_for(&v, "speed");
    let t = std::time::Instant::now();
    s.sync(&v).unwrap();
    let cold = t.elapsed();
    let t = std::time::Instant::now();
    let st = s.sync(&v).unwrap();
    let warm = t.elapsed();
    assert!(!st.changed());
    let t = std::time::Instant::now();
    let hits = s.search("topic7 lorem", 5).unwrap();
    let q = t.elapsed();
    println!("cold index {:?}, warm sync {:?}, search {:?}", cold, warm, q);
    assert_eq!(hits.len(), 5);
    assert!(warm.as_millis() < 1500 && q.as_millis() < 500);
}
