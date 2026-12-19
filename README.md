# local-memory

[![crates.io](https://img.shields.io/crates/v/local-memory.svg)](https://crates.io/crates/local-memory)
[![release](https://img.shields.io/github/v/release/rajarshighoshal/local-memory.svg)](https://github.com/rajarshighoshal/local-memory/releases/latest)
[![license: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

Persistent local semantic memory for AI coding agents over the Model Context Protocol (MCP). Set it up once and Claude Code, Codex CLI, Google Antigravity (`agy`), Gemini CLI, Cursor, Windsurf, oh-my-pi (`omp`), opencode, Kimi CLI, and Claude Desktop all read from and write to the same local SQLite database.

`local-memory` compiles down to a single Rust binary with [sqlite-vec](https://github.com/asg017/sqlite-vec) and SQLite FTS5 linked in statically. Embeddings come from a local [llama.cpp](https://github.com/ggml-org/llama.cpp) server (`llama-server` on `127.0.0.1:11434`). After the one-time GGUF model download, it makes zero network calls: no cloud database, no API keys, no telemetry, no Docker, and no Python environment.

> Formerly published as `opencode-memory`. Existing `.opencode-memory/project.db` and `~/.config/opencode/memory/global.db` databases open automatically with no migration step.

## Let your coding agent install it

Paste this prompt into Claude Code, Codex, Antigravity (`agy`), Cursor, Gemini CLI, opencode, or `omp`:

```text
Install and wire up local-memory on this machine using the "Agent install runbook" in https://raw.githubusercontent.com/rajarshighoshal/local-memory/main/README.md. Install llama.cpp if missing, install the local-memory binary, wire memory-global and memory-project into every coding assistant installed on this machine without overwriting existing settings, run the read-only MCP health check, and list which assistants I need to restart.
```

### Agent install runbook

Follow these four steps in order when installing `local-memory` on a user's machine:

1. Check `command -v llama-server`. If missing, install `llama.cpp` for the host OS (ask the user before running `sudo`):
   - macOS or Linux Homebrew: `brew install llama.cpp`
   - Arch Linux (AUR): `yay -S --needed llama.cpp-bin` (or `paru`)
   - Fedora: `sudo dnf install -y llama-cpp`
   - Nix: `nix profile install nixpkgs#llama-cpp`
   - Other Linux distros: build `llama-server` from <https://github.com/ggml-org/llama.cpp>
   - Windows: native Windows is unsupported; run inside WSL2 and follow the Linux steps.
2. Install the `local-memory` binary:
   ```bash
   # Prebuilt macOS/Linux binary (aarch64 and x86_64, no Rust toolchain required)
   curl --proto '=https' --tlsv1.2 -LsSf https://github.com/rajarshighoshal/local-memory/releases/latest/download/local-memory-installer.sh | sh

   # Or install via Cargo if prebuilt binaries do not cover the target
   cargo binstall -y local-memory || cargo install local-memory
   ```
   Resolve the absolute binary path (`~/.local/bin/local-memory` or `~/.cargo/bin/local-memory`). Write that absolute path into MCP config files so GUI apps and background daemons with minimal `PATH` still find the binary.
3. Plug `local-memory` into every installed assistant. The wiring script detects installed tools, backs up modified files as `<file>.bak.<timestamp>`, registers `memory-global` + `memory-project`, auto-allows non-destructive memory tools (`memory_delete` stays confirmation-gated), adds `<5ms` read-only `SessionStart` startup context hooks for Claude Code and Antigravity, and syncs a 3-line `## Memory` rule:
   ```bash
   curl -fsSL https://raw.githubusercontent.com/rajarshighoshal/local-memory/main/wire-memory-mcp.sh | bash
   ```
   If wiring a client manually, use the schemas in [Per-client MCP configuration](#per-client-mcp-configuration). On Claude Desktop, register `memory-global` only (Desktop runs with working directory `/`, not a project folder).
4. Run a read-only health check (creates no test memories):
   ```bash
   local-memory status
   ```
   Or test the stdio JSON-RPC `memory_health` handshake directly:
   ```bash
   python3 -c '
   import json, os, shutil, subprocess
   b = shutil.which("local-memory") or os.path.expanduser("~/.local/bin/local-memory")
   p = subprocess.Popen([b, "global"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
   reqs = [
       {"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"setup-check","version":"1.0"}}},
       {"jsonrpc":"2.0","method":"notifications/initialized"},
       {"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"memory_health","arguments":{}}}
   ]
   out, err = p.communicate("\n".join(json.dumps(r) for r in reqs) + "\n", timeout=30)
   msgs = [json.loads(line) for line in out.splitlines() if line.strip()]
   health_text = next(m["result"]["content"][0]["text"] for m in msgs if m.get("id") == 2)
   assert "\"status\": \"healthy\"" in health_text, f"health check failed: {health_text} {err}"
   print("local-memory verified healthy:", b)
   '
   ```
   To pre-download the default 4.28 GB GGUF model now instead of waiting on the first query, call `memory_search` once with `{"query": "ping", "mode": "semantic", "limit": 1}` (or run `./llama-embed.sh prefetch` from a git checkout). Then tell the user which running CLI or IDE sessions to restart so the new MCP servers attach.

## Why use a local MCP memory server

Coding sessions start blank, and switching between Claude Code, Codex, Antigravity, and Cursor traps project context inside separate chat histories. Static instruction files (`CLAUDE.md`, `AGENTS.md`, `.cursorrules`) load every line into every prompt regardless of relevance. Hosted memory services send architecture notes, bug reports, and code snippets to external servers.

| Property | `CLAUDE.md` / `AGENTS.md` | Hosted memory APIs | `local-memory` |
|---|---|---|---|
| Outbound network traffic | None | Every read and write | None after model download (loopback only) |
| Runtime dependencies | None | API key + network | 1 static Rust binary + `llama-server` |
| Retrieval method | Whole file injected every turn | Vector or hybrid | Vector KNN + FTS5 BM25 hybrid (RRF) + exact + graph |
| Cross-client sharing | Duplicate or symlink files per tool | Per cloud account | Shared SQLite WAL across all MCP clients |
| Idle RAM usage | 0 MB | 0 MB | 4 to 10 MB (`llama-server` unloads after 5 min idle) |
| Updating stale facts | Manual file edits | Varies by service | Versioned supersession (`parent_id`, `superseded_by`) |

## How it works

```text
  Claude Code · Codex · Antigravity · Gemini CLI · Cursor · omp · opencode
                 │                                        │
                 │ MCP over stdio                         │ MCP over loopback HTTP (:11435)
                 ▼                                        ▼
        ┌──────────────────────────────────────────────────────────────────┐
        │  local-memory  (single Rust binary, ~4–10 MB RSS)                │
        │  ├─ global scope:  ~/.config/local-memory/global.db              │
        │  ├─ project scope: <repo-root>/.local-memory/project.db          │
        │  ├─ SQLite WAL + sqlite-vec (vec0 cosine) + FTS5 trigram BM25    │
        │  ├─ weekly VACUUM INTO backup, quick_check, graph consolidation  │
        │  └─ lazy-starts llama-server (:11434) with 5-min idle unload     │
        └──────────────────────────────────────────────────────────────────┘
```

- **Two scopes**: `global` stores cross-project preferences and reusable engineering lessons in `~/.config/local-memory/global.db`. `project` walks up to the enclosing Git or project root and stores repository decisions, root causes, and experiment results in `<repo>/.local-memory/project.db`. Move or rename the repository folder and its memory travels with it.
- **Hybrid search**: `semantic` runs cosine KNN over `sqlite-vec`. `hybrid` (aliased as `ranked`) fuses vector KNN with FTS5 trigram BM25 using Reciprocal Rank Fusion so exact symbol names, CLI flags, and error codes rank alongside conceptual matches. `exact` runs case-insensitive substring matching. All modes honor `tags` (`any` or `all`) and `after`/`before` ISO dates.
- **On-demand embeddings with automatic unload**: The first tool call that needs an embedding spawns `llama-server` on `127.0.0.1:11434` with `-m <local-gguf> --cache-ram 0 --sleep-idle-seconds 300`. After 5 minutes without an embedding request, `llama-server` exits and frees the entire model from RAM.
- **Association graph**: A weekly background pass scores pairwise cosine similarity across stored vectors, prunes dangling edges, and populates `memory_graph` for `connected`, `path`, `subgraph`, `infer`, and `suggest` queries.
- **Scope-aware MCP instructions**: During the MCP `initialize` handshake, `local-memory` returns concise scope-specific recall and storage rules in `ServerInfo.instructions`, so connected agents search and version memories without extra system-prompt configuration.

## Manual install (from source)

```bash
git clone https://github.com/rajarshighoshal/local-memory.git
cd local-memory
./install.sh           # builds release binary, prefetches & SHA-256 verifies GGUF
./wire-memory-mcp.sh   # configures all installed coding assistants
./doctor.sh            # checks binary, endpoints, SQLite integrity, and graph edges
```

## Per-client MCP configuration

`./wire-memory-mcp.sh` writes these entries automatically using the absolute path to `local-memory`. No environment variables are required for default settings.

| Client | Config location | Scopes to register |
|---|---|---|
| Claude Code CLI | `~/.claude.json` (`claude mcp add -s user ...`) | `global` + `project` |
| Codex CLI | `~/.codex/config.toml` (`[mcp_servers.*]`) | `global` + `project` |
| Google Antigravity (`agy`) | `~/.gemini/config/mcp_config.json` (`mcpServers`) | `global` + `project` |
| Gemini CLI | `~/.gemini/settings.json` (`mcpServers`) | `global` + `project` |
| Cursor | `~/.cursor/mcp.json` (`mcpServers`) | `global` + `project` |
| Windsurf | `~/.codeium/windsurf/mcp_config.json` (`mcpServers`) | `global` + `project` |
| oh-my-pi (`omp`) | `~/.omp/agent/mcp.json` (`mcpServers`, stdio or HTTP `:11435`) | `global` + `project` |
| opencode | `~/.config/opencode/opencode.json` or `opencode.jsonc` (`mcp`) | `global` + `project` |
| Kimi CLI | `~/.kimi/mcp.json` (`mcpServers`) | `global` + `project` |
| Claude Desktop | `~/Library/Application Support/Claude/claude_desktop_config.json` (macOS) | `global` only |

Standard JSON `mcpServers` format (Antigravity, Gemini CLI, Cursor, Windsurf, Kimi, Claude Code):

```json
{
  "mcpServers": {
    "memory-global": {
      "command": "/ABSOLUTE/PATH/TO/local-memory",
      "args": ["global"]
    },
    "memory-project": {
      "command": "/ABSOLUTE/PATH/TO/local-memory",
      "args": ["project"]
    }
  }
}
```

Codex CLI (`~/.codex/config.toml`):

```toml
[mcp_servers.memory-global]
command = "/ABSOLUTE/PATH/TO/local-memory"
args = ["global"]

[mcp_servers.memory-project]
command = "/ABSOLUTE/PATH/TO/local-memory"
args = ["project"]
```

opencode (`~/.config/opencode/opencode.jsonc`):

```jsonc
{
  "mcp": {
    "memory-global": { "type": "local", "command": ["/ABSOLUTE/PATH/TO/local-memory", "global"], "enabled": true },
    "memory-project": { "type": "local", "command": ["/ABSOLUTE/PATH/TO/local-memory", "project"], "enabled": true }
  }
}
```

### Optional shared HTTP daemon

If you run several HTTP-capable MCP clients at once, `local-memory serve` hosts both scopes in a single ~10 MB loopback process:

```bash
mkdir -p ~/.config/local-memory
head -c 32 /dev/urandom | base64 > ~/.config/local-memory/daemon.token
chmod 600 ~/.config/local-memory/daemon.token

local-memory serve --listen 127.0.0.1:11435 \
  --token-file ~/.config/local-memory/daemon.token
```

Point Streamable HTTP clients at `http://127.0.0.1:11435/mcp/global` and `http://127.0.0.1:11435/mcp/project` with `Authorization: Bearer <token>`. `/health` returns daemon readiness. The daemon rejects non-loopback bind addresses (`0.0.0.0` or LAN IPs) and symlink or world-readable token files. `/mcp/project` resolves the workspace directory from `X-Project-Root`, `/mcp/project?root=/abs/path`, or the client's MCP `roots/list` response, anchoring subdirectories to the enclosing repo root.

## Terminal CLI & startup hooks

You can also query, save, and inspect memories directly from the shell or scripts without an MCP session:

```bash
local-memory status
local-memory list --scope project --limit 5
local-memory search --scope project --mode hybrid "sqlite locking"
local-memory store --scope project --tags "arch,db" --type decision "Use WAL + busy_timeout=5000 across concurrent MCP processes."
```

`local-memory hook claude` and `local-memory hook agy` read SQLite directly in read-only mode (`<5ms`, no `llama-server` call and no `.local-memory/` created in empty directories) to inject up to 3 global preferences and 5 recent project memories at `SessionStart`. `./wire-memory-mcp.sh` registers both hooks automatically.

## MCP tools (8 tools)

| Tool | Key arguments | Output / behavior |
|---|---|---|
| `memory_store` | `content`, `metadata?: {tags, type, ...}`, `conversation_id?` | Exact SHA-256 dedup + 24-hour cosine near-duplicate check (`0.85` threshold). Preserves custom metadata alongside model provenance. |
| `memory_search` | `query?`, `mode?: "semantic"\|"hybrid"\|"ranked"\|"exact"`, `tags?`, `tag_match?: "any"\|"all"`, `after?`, `before?`, `limit?`, `include_superseded?` | Ranked results with hash, ISO creation timestamp, and tags. Empty query with tag/date filters runs a chronological filtered browse. |
| `memory_list` | `page?`, `page_size?`, `tags?`, `tag_match?`, `memory_type?` | Paginated JSON list (`1..100` per page). |
| `memory_update` | `content_hash`, `updates`, `versioned?: bool` | `versioned: false` updates `tags`, `memory_type`, or `metadata` in place. `versioned: true` embeds `updates.content`, links `parent_id` + `version`, and sets `superseded_by` on the old row so default searches hide it. |
| `memory_delete` | `content_hash?`, `tags?`, `tag_match?`, `before?`, `after?`, `dry_run?: bool` | Soft-deletes matching memories and drops their vectors and graph edges. Rejects unfiltered calls; `dry_run: true` previews count and hashes. |
| `memory_graph` | `action: "connected"\|"path"\|"subgraph"\|"infer"\|"suggest"`, `hash?`, `target?`, `max_hops?`, `limit?` | Traverses or predicts links in `memory_graph` using BFS or stored embeddings (no live embedding call required). |
| `memory_health` | *(none)* | Runs SQLite validation and reports live memory count, DB size, embedding model, and session query latency. |
| `memory_stats` | *(none)* | Reports backend path, active embedding model, and server telemetry. |

## Environment variables

Every variable is optional. Defaults target `Qwen3-Embedding-4B-GGUF:Q8_0` (2560 dimensions) on `127.0.0.1:11434`.

| Variable | Default | Purpose |
|---|---|---|
| `MCP_MEMORY_SQLITE_PATH` | *(auto by scope)* | Explicit absolute SQLite DB path override |
| `MEMORY_EMBED_MODEL_PATH` | *(auto from HF cache)* | Local `.gguf` file path for offline or custom-model setups |
| `MEMORY_EMBED_REPO` | `Qwen/Qwen3-Embedding-4B-GGUF:Q8_0` | Hugging Face `org/repo:quant` used for cache resolution or first-run fetch |
| `MEMORY_EMBED_PORT` | `11434` | Local port for `llama-server` |
| `MEMORY_EMBED_IDLE_SECS` | `300` | Idle seconds before `llama-server` exits (`0` or `-1` keeps model loaded) |
| `MCP_EXTERNAL_EMBEDDING_URL` | `http://127.0.0.1:11434/v1/embeddings` | OpenAI-compatible embeddings endpoint |
| `MCP_EXTERNAL_EMBEDDING_MODEL` | `qwen3-embedding-4b` | Model name recorded in each memory's provenance metadata |
| `MCP_EXTERNAL_EMBEDDING_DIM` | `2560` | Vector width for newly created DBs (existing DBs keep their created width) |
| `MCP_SEMANTIC_DEDUP_ENABLED` | `true` | Near-duplicate cosine check within `MCP_SEMANTIC_DEDUP_TIME_WINDOW_HOURS` (`24`) at `MCP_SEMANTIC_DEDUP_THRESHOLD` (`0.85`) |
| `MCP_RECENCY_HALFLIFE_DAYS` | `0` *(off)* | Exponential age decay on search scores when `> 0` |
| `MCP_EVICTION_ENABLED` | `false` | Weekly soft-eviction of memories older than `MCP_EVICTION_MAX_AGE_DAYS` (`365`) below `MCP_EVICTION_MIN_SALIENCE` (`0.05`) with `MCP_EVICTION_HALFLIFE_DAYS` (`90`) |

## FAQ

### Does `local-memory` make any network requests?

No, once the `.gguf` model file is on disk. SQLite and `sqlite-vec` are compiled directly into the `local-memory` binary, and embedding requests go strictly to `http://127.0.0.1:11434/v1/embeddings`. When a cached `.gguf` exists under `~/.cache/huggingface/hub/` (or `MEMORY_EMBED_MODEL_PATH`), `local-memory` verifies its SHA-256 hash locally and launches `llama-server -m <file>`, avoiding `llama.cpp`'s `-hf` online check.

For an air-gapped machine, copy any GGUF embedding model over USB/SCP and set:

```bash
export MEMORY_EMBED_MODEL_PATH=/opt/models/Qwen3-Embedding-4B-Q8_0.gguf
export MCP_EXTERNAL_EMBEDDING_DIM=2560
```

### How much RAM does it use when active vs. idle?

- **Idle (> 5 minutes since last embed)**: **4 to 10 MB RSS** for `local-memory`, **0 MB** for `llama-server`. `local-memory` launches `llama-server` with `--sleep-idle-seconds 300`, so `llama-server` exits automatically after 5 minutes of inactivity.
- **Active embedding**: **~4.8 GB RSS** with the default `Qwen3-Embedding-4B-Q8_0.gguf` (`--cache-ram 0` disables `llama-server`'s default 8 GiB causal prompt cache). Cold reload takes ~1.9 seconds on Apple Silicon; warm single-query embedding takes ~23 ms.
- **Freeing RAM immediately before running a large local LLM**: Run `./embed-suspend.sh` to stop `llama-server` right away, and `./embed-resume.sh` afterward (or let the next `memory_store` / `memory_search` call lazy-start it).

### How do I use a smaller embedding model on an 8 GB or 16 GB laptop?

Download a smaller GGUF embedding model (for example `nomic-embed-text-v1.5` Q8_0 at ~140 MB / 768 dims, or `bge-small-en-v1.5` at <100 MB / 384 dims) and pass three env vars in your MCP config:

```json
{
  "mcpServers": {
    "memory-global": {
      "command": "/ABSOLUTE/PATH/TO/local-memory",
      "args": ["global"],
      "env": {
        "MEMORY_EMBED_MODEL_PATH": "/Users/you/models/nomic-embed-text-v1.5.Q8_0.gguf",
        "MCP_EXTERNAL_EMBEDDING_MODEL": "nomic-embed-text-v1.5",
        "MCP_EXTERNAL_EMBEDDING_DIM": "768"
      }
    }
  }
}
```

A new database creates its `vec0` table at `768` dimensions. Existing databases retain the vector width they were created with; start a fresh `.db` file (or move the old one aside) when changing embedding dimensions.

### Can Claude Code, Codex, Antigravity, and Cursor share the database at the same time?

Yes. Every connection opens SQLite in `WAL` journal mode with `busy_timeout = 5000` ms, and weekly maintenance tasks coordinate through atomic `.lock` directories next to the database file. Multiple `stdio` processes across different editors and terminals can read and write concurrently without corrupting the database or double-running backups.

### I used `opencode-memory` previously. Do I need to migrate my databases?

No. `local-memory` checks `<repo>/.local-memory/project.db` first and automatically falls back to `<repo>/.opencode-memory/project.db` if an older database is present. Global scope does the same for `~/.config/local-memory/global.db` and `~/.config/opencode/memory/global.db`.

If you want to rename the directories cleanly on disk:

```bash
mv ~/.config/opencode/memory ~/.config/local-memory
mv /path/to/repo/.opencode-memory /path/to/repo/.local-memory
```

### Where do my memories live on disk, and how do I back up or inspect them?

- Global database: `~/.config/local-memory/global.db` (automatic weekly snapshots in `~/.config/local-memory/backups/`, pruned after 90 days).
- Project database: `<repo-root>/.local-memory/project.db` (snapshots in `<repo-root>/.local-memory/backups/`). Add `.local-memory/` to `.gitignore` so personal or repo-local notes are not committed to Git.
- Manual backup and integrity check:
  ```bash
  ./backup-memory.sh
  ./doctor.sh
  sqlite3 ~/.config/local-memory/global.db "SELECT substr(content_hash,1,12), memory_type, tags, created_at_iso FROM memories WHERE deleted_at IS NULL;"
  ```

## Repository layout

| Path | Purpose |
|---|---|
| `rust-memory/` | Rust crate (`local-memory`) and architecture notes (`DESIGN.md`) |
| `wire-memory-mcp.sh` | Auto-detects and configures installed MCP coding assistants |
| `install.sh`, `configs/` | Source build, model prefetch, and per-client config templates |
| `doctor.sh` | End-to-end health check (binary, endpoints, SQLite `quick_check`, graph edges) |
| `llama-embed.sh`, `embed-suspend.sh`, `embed-resume.sh` | Manual lifecycle and RAM-release helpers for `llama-server` |
| `backup-memory.sh`, `maintain-memory.sh` | On-demand `VACUUM INTO` snapshot and `PRAGMA optimize` scripts |
| `memory-mcp` | Legacy compatibility wrapper (`exec`s `local-memory`) |
| `llms.txt` | Compact machine-readable spec and install runbook for LLM agents |

## Development

```bash
cd rust-memory
cargo build --release
cargo test
cargo clippy --all-targets -- -D warnings
```

## License

[MIT](LICENSE) © Rajarshi Ghoshal
