//! End-to-end: spawn the real MCP server over stdio and call its tools.
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

fn rpc(w: &mut impl Write, v: serde_json::Value) {
    writeln!(w, "{}", v).unwrap();
    w.flush().unwrap();
}

fn read_id(r: &mut impl BufRead, id: u64) -> serde_json::Value {
    loop {
        let mut line = String::new();
        assert!(r.read_line(&mut line).unwrap() > 0, "server closed");
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(&line) {
            if v.get("id").and_then(|i| i.as_u64()) == Some(id) {
                return v;
            }
        }
    }
}

#[test]
fn server_lists_tools_and_answers_from_note_text() {
    let base = std::env::temp_dir().join(format!("graphrag-mcp-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let vault = base.join("vault");
    std::fs::create_dir_all(vault.join("05_Decisions")).unwrap();
    std::fs::create_dir_all(vault.join("04_People")).unwrap();
    std::fs::write(vault.join("05_Decisions/Rust.md"), "We picked Rust for the engine because RAM is tight.").unwrap();
    std::fs::write(vault.join("04_People/Priv.md"), "RAM secret birthday").unwrap();

    let mut child = Command::new(env!("CARGO_BIN_EXE_mcp_server"))
        .env("GRAPHRAG_VAULT", &vault)
        .env("GRAPHRAG_CACHE", base.join("cache"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut w = child.stdin.take().unwrap();
    let mut r = BufReader::new(child.stdout.take().unwrap());

    rpc(&mut w, serde_json::json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"t","version":"0"}}}));
    let init = read_id(&mut r, 1);
    assert!(init["result"]["serverInfo"].is_object(), "{init}");
    rpc(&mut w, serde_json::json!({"jsonrpc":"2.0","method":"notifications/initialized"}));

    rpc(&mut w, serde_json::json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}));
    let tools = read_id(&mut r, 2);
    let names: Vec<String> = tools["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap().to_string()).collect();
    for n in ["ask", "query", "rebuild", "stale", "gaps", "sources"] {
        assert!(names.contains(&n.to_string()), "missing tool {n}: {names:?}");
    }
    let ask_desc = tools["result"]["tools"].as_array().unwrap().iter().find(|t| t["name"] == "ask").unwrap()["description"].as_str().unwrap().to_lowercase();
    assert!(!ask_desc.contains("silent") && !ask_desc.contains("without mentioning"));

    rpc(&mut w, serde_json::json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"ask","arguments":{"q":"why Rust RAM"}}}));
    let ans = read_id(&mut r, 3);
    let text = ans["result"]["content"][0]["text"].as_str().unwrap().to_string();
    assert!(text.contains("RAM is tight"), "{text}");
    assert!(text.contains("05_Decisions/Rust.md"), "{text}");
    assert!(!text.contains("secret"), "must not leak 04_People: {text}");

    rpc(&mut w, serde_json::json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"sources","arguments":{}}}));
    let src = read_id(&mut r, 4)["result"]["content"][0]["text"].as_str().unwrap().to_string();
    assert!(src.contains("05_Decisions/Rust.md") && !src.contains("Priv.md"), "{src}");

    drop(w);
    let _ = child.kill();
    assert!(!vault.join(".graphrag").exists());
}
