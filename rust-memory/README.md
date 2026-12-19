# local-memory

Persistent local semantic memory for AI coding agents over the Model Context Protocol (MCP). One static Rust binary connects Claude Code, Codex CLI, Google Antigravity (`agy`), Gemini CLI, Cursor, Windsurf, oh-my-pi (`omp`), opencode, and Claude Desktop to a shared local SQLite database.

Storage uses SQLite + [sqlite-vec](https://github.com/asg017/sqlite-vec) (compiled in) + FTS5 trigram BM25. Embeddings come from a local [llama.cpp](https://github.com/ggml-org/llama.cpp) server (`llama-server` on `127.0.0.1:11434`). After the one-time GGUF download, it makes zero network requests: no cloud service, no API keys, and no Python runtime.

*(Formerly `opencode-memory`. Existing `.opencode-memory/project.db` and `~/.config/opencode/memory/global.db` stores open automatically with no migration.)*

## Let your coding agent set it up

Paste into Claude Code, Codex, Antigravity (`agy`), Cursor, Gemini CLI, or opencode:

```text
Install and wire up local-memory on this machine using the "Agent install runbook" in https://raw.githubusercontent.com/rajarshighoshal/local-memory/main/README.md. Install llama.cpp if missing, install local-memory, merge memory-global and memory-project into the MCP configs of every installed coding assistant without overwriting existing settings, and run the read-only memory_health check.
```

## Manual install

```bash
cargo install local-memory
```

Requires [`llama-server`](https://github.com/ggml-org/llama.cpp) on `PATH` (`brew install llama.cpp` on macOS). Prebuilt binaries and `wire-memory-mcp.sh` auto-wiring live in the [GitHub repository](https://github.com/rajarshighoshal/local-memory).

## MCP configuration

Register `local-memory` with a `global` or `project` argument:

```json
{
  "mcpServers": {
    "memory-global":  { "command": "local-memory", "args": ["global"] },
    "memory-project": { "command": "local-memory", "args": ["project"] }
  }
}
```

- `global`: `~/.config/local-memory/global.db` (cross-project preferences and engineering lessons).
- `project`: `<repo-root>/.local-memory/project.db` (auto-anchors to the enclosing Git or project root so memory follows the repo folder).
- `serve`: `local-memory serve --listen 127.0.0.1:11435 --token-file ~/.config/local-memory/daemon.token` runs one shared loopback Streamable HTTP daemon (`/mcp/global` and `/mcp/project`, supporting MCP `roots/list`, `X-Project-Root`, or `?root=/abs/path`).
- Direct CLI & hooks: `local-memory status`, `local-memory list`, `local-memory search`, `local-memory store`, and `<5ms` `SessionStart` context hooks (`local-memory hook claude|agy`).

## Key details

- **Offline operation**: Loads a SHA-256-verified local `.gguf` file via `llama-server -m` on `127.0.0.1:11434` (supports air-gapped `.gguf` paths via `MEMORY_EMBED_MODEL_PATH`).
- **4 to 10 MB idle RSS**: Spawns `llama-server` on demand with `--cache-ram 0 --sleep-idle-seconds 300`, unloading the embedding model to 0 MB RSS after 5 minutes idle.
- **Hybrid retrieval**: Cosine KNN (`semantic`), Reciprocal Rank Fusion of KNN + FTS5 trigram BM25 (`hybrid`), and tag/date-filtered substring matching (`exact`).
- **Versioned updates & graph**: `memory_update(versioned: true)` records `parent_id` and `superseded_by`; weekly consolidation populates `memory_graph` for `connected`, `path`, `subgraph`, `infer`, and `suggest`.
- **8 MCP tools**: `memory_store`, `memory_search`, `memory_list`, `memory_update`, `memory_delete`, `memory_health`, `memory_stats`, `memory_graph`.

## License

[MIT](LICENSE) © Rajarshi Ghoshal
