# local-memory

Offline, local-first **semantic memory MCP server for AI coding agents** — one self-contained Rust binary speaking the **Model Context Protocol (MCP)** over `stdio` or authenticated loopback Streamable HTTP. Share one persistent local memory across **Claude Code**, **Codex CLI**, **Google Antigravity (`agy`)**, **Gemini CLI**, **Cursor**, **Claude Desktop**, **oh-my-pi (`omp`)**, and **opencode**.

Storage uses **SQLite + [sqlite-vec](https://github.com/asg017/sqlite-vec)** (statically compiled in) + **FTS5** trigram BM25; embeddings run locally via **[llama.cpp](https://github.com/ggml-org/llama.cpp)** (`llama-server`). Zero cloud calls, zero API keys, zero Python runtime, and ~10 MB idle RSS (`llama-server` unloads automatically after 5 minutes idle).

*(Formerly `opencode-memory`; existing `.opencode-memory/project.db` and `~/.config/opencode/memory/global.db` databases open automatically with no migration.)*

## One-Prompt Setup (For Coding Agents)

Paste into Claude Code, Codex, Antigravity (`agy`), Cursor, Gemini CLI, or opencode:

```text
Install and wire up local-memory on this machine by following the "Agent Self-Install & Plug-In Runbook" in https://raw.githubusercontent.com/rajarshighoshal/local-memory/main/README.md — install llama.cpp if missing, install local-memory, merge memory-global and memory-project into the MCP configs of every installed coding assistant without overwriting existing settings, and verify with a read-only memory_health probe.
```

## Install

```bash
cargo install local-memory
```

Requires [`llama-server`](https://github.com/ggml-org/llama.cpp) on `PATH` (`brew install llama.cpp` on macOS). Prebuilt binaries, `wire-memory-mcp.sh` multi-client auto-setup, and offline air-gapped instructions are in the [GitHub repository](https://github.com/rajarshighoshal/local-memory).

## Quick Setup

Point any MCP client at `local-memory` with a `global` or `project` scope argument:

```json
{
  "mcpServers": {
    "memory-global":  { "command": "local-memory", "args": ["global"] },
    "memory-project": { "command": "local-memory", "args": ["project"] }
  }
}
```

- `global` stores cross-project user preferences and lessons in `~/.config/local-memory/global.db`.
- `project` auto-anchors to the enclosing Git/project root (`<repo>/.local-memory/project.db`) so project memory follows the folder if moved or renamed.

Or run one shared loopback Streamable HTTP daemon for multiple simultaneous clients:

```bash
local-memory serve --listen 127.0.0.1:11435 \
  --token-file ~/.config/local-memory/daemon.token
```

## Features

- **Offline & private**: 100% local SQLite + loopback `llama.cpp`; zero outbound network requests once the GGUF model is cached (`MEMORY_EMBED_MODEL_PATH` supported for air-gapped machines).
- **Hybrid retrieval**: Cosine KNN (`semantic`), Reciprocal Rank Fusion of KNN + FTS5 trigram BM25 (`hybrid`), and filtered substring search (`exact`).
- **Low memory footprint**: Lazily starts `llama-server` with `--cache-ram 0 --sleep-idle-seconds 300`, dropping embedding model RAM to 0 MB when idle.
- **Versioned facts & association graph**: `memory_update(versioned: true)` tracks `parent_id` + `superseded_by`; weekly consolidation builds a similarity graph queryable via `memory_graph` (`connected`, `path`, `subgraph`, `infer`, `suggest`).
- **8 MCP tools**: `memory_store`, `memory_search`, `memory_list`, `memory_update`, `memory_delete`, `memory_health`, `memory_stats`, `memory_graph`.

## License

[MIT](LICENSE) © Rajarshi Ghoshal
