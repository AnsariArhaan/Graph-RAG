# Graph-RAG

Graph memory for coding agents. Turns your Markdown vault into a persistent, relationship-aware memory that agents can actually use.

## Why this exists

Normal RAG finds similar text. Graph-RAG finds relationships: which note links to which project, decision, or person — and why. For large vaults, that's what makes an agent answer from your knowledge instead of guessing.

## What it does today

- Scans only six vault folders: `00_System`, `01_Projects`, `02_Knowledge`, `03_AI`, `05_Decisions`, `06_Research`. Nothing else is read (no `04_People`, no `.obsidian`, no hidden folders).
- Reads note text and ranks notes with BM25 full-text search, so "what did I decide about X" returns the matching passage and the note path.
- Resolves `[[links]]` (alias, `#heading`, `^block`, folder paths) to real notes, so each result also shows linked and backlinked notes.
- Keeps its index outside the vault (`~/.graphrag`, or `GRAPHRAG_CACHE`). Only changed notes are re-read.
- Runs as an MCP server over stdio with tools: `ask`, `query`, `rebuild`, `stale`, `gaps`, `sources`.

Not built yet: entity extraction, communities, LLM-written reports, vector search.

## Requirements

- Windows, macOS, or Linux
- Rust stable + Cargo
- Visual Studio Build Tools (Windows) or Xcode Command Line Tools (macOS)

## Install

```bash
cargo build --release
```

Set the vault path (required, there is no default):

```bash
export GRAPHRAG_VAULT=/path/to/your/vault      # PowerShell: $env:GRAPHRAG_VAULT = 'D:\vault'
./target/release/mcp_server                    # MCP server on stdio
./target/release/graph-rag /path/to/vault --query "rust decision"   # CLI
```

Windows + Codex: `.\install.ps1 -Vault 'D:\path\to\vault'` builds, installs and writes the Codex MCP config (with `GRAPHRAG_VAULT` set).

## Tests

```bash
cargo test
```

## Privacy

Only the six folders above are read. The index is a copy of those notes' text, stored under `~/.graphrag`; keep that folder private. The server is read-only and never writes into the vault.

## Roadmap

- [x] Vault indexer with folder allowlist and link resolution
- [x] Full-text search over note text
- [x] MCP server
- [ ] SQLite FTS5 index with heading-level passages
- [ ] Entities and communities
- [ ] Plugin install for Claude Code / Antigravity

## License

MIT, see LICENSE.txt.
