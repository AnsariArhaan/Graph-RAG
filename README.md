# Graph-RAG

Graph memory for coding agents. Turns your Markdown vault into a persistent, relationship-aware memory that agents can actually use.

## Why this exists

Normal RAG finds similar text. Graph-RAG finds relationships: which note links to which project, decision, or person — and why. For large vaults, that's what makes an agent answer from your knowledge instead of guessing.

## Features

- Scan a vault of Markdown notes and build a graph of notes + entities
- Follow links (edges) to find related notes, not just nearest chunks
- Use the vault as persistent memory for coding agents
- Runs locally, Rust — fast, low RAM, no server needed

## Requirements

- Windows, macOS, or Linux
- Rust stable + Cargo
- Visual Studio Build Tools (Windows, for MSVC linker) or Xcode Command Line Tools (macOS)

## Install

```bash
cargo install --path .
```

This builds `graph-rag` and puts it in your Cargo bin directory.

## Quick start

```bash
graph-rag --help
```

> Full commands coming soon — currently in early development.

## Use as a plugin

Graph-RAG is designed to plug into coding agents:

```bash
codex -plugin GraphRAG
```

Compatible targets:

- Claude Code
- Codex
- Antigravity

Plugin wiring is planned; the core binary is being built first.

## How it works

1. Indexer scans allowed folders and reads `.md` files
2. Each note becomes a node; entities (projects, decisions, people, topics) become nodes too
3. Links between them become edges
4. On a question, we traverse the graph to collect related notes
5. The agent answers from those cited notes

State is kept outside the vault, so your notes stay untouched.

## Status

Early development. Toolchain and project setup are done; indexer and MCP layers are next.

## Roadmap

- [ ] Vault indexer (Markdown scan + link map)
- [ ] Graph store + related-notes traversal
- [ ] MCP server for Claude Code / Codex / Antigravity
- [ ] Plugin install + example vault

## License

MIT — see LICENSE.
