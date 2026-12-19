# local-memory

[![crates.io](https://img.shields.io/crates/v/local-memory.svg)](https://crates.io/crates/local-memory)
[![release](https://img.shields.io/github/v/release/rajarshighoshal/local-memory.svg)](https://github.com/rajarshighoshal/local-memory/releases/latest)
[![license: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

Offline, local-first **semantic memory MCP server for AI coding agents** in a single Rust binary. Connect it once and **Claude Code**, **Codex CLI**, **Google Antigravity (`agy`)**, **Gemini CLI**, **Cursor**, **Claude Desktop**, **oh-my-pi (`omp`)**, **Kimi CLI**, and **opencode** all read from and write to the same persistent local database over the Model Context Protocol (MCP).

Storage uses **SQLite + [sqlite-vec](https://github.com/asg017/sqlite-vec)** (statically compiled in) with **FTS5** trigram keyword indexing. Embeddings run locally through **[llama.cpp](https://github.com/ggml-org/llama.cpp)** (`llama-server`). After the one-time model download, **zero network calls** occur: no cloud database, no API keys, no telemetry, no Docker, and no Python runtime.

> *Formerly published as `opencode-memory`. Existing `.opencode-memory/project.db` and `~/.config/opencode/memory/global.db` stores are detected and opened automatically with no manual migration.*

## One-Prompt Install (Let Your Coding Agent Set It Up)

Paste this prompt into **Claude Code**, **Codex**, **Antigravity (`agy`)**, **Cursor**, **Gemini CLI**, **opencode**, or **omp**:

```text
Install and wire up local-memory on this machine by following the "Agent Self-Install & Plug-In Runbook" in https://raw.githubusercontent.com/rajarshighoshal/local-memory/main/README.md (or /llms.txt). Install llama.cpp if missing, install the local-memory binary, merge memory-global and memory-project into the MCP configs of every coding assistant installed on this machine without overwriting existing settings, verify with a read-only MCP memory_health probe, and tell me which assistants to restart.
```

### Agent Self-Install & Plug-In Runbook

If you are an AI coding agent setting up `local-memory` for the user, run these four steps in order:

1. **Ensure `llama-server` (`llama.cpp`) is on `PATH`**:
   - Check `command -v llama-server`.
   - If missing, install `llama.cpp` for the host OS (ask before `sudo` or system package changes):
     - macOS / Homebrew: `brew install llama.cpp`
     - Arch Linux (AUR): `yay -S --needed llama.cpp-bin` (or `paru`)
     - Fedora: `sudo dnf install -y llama-cpp`
     - Nix: `nix profile install nixpkgs#llama-cpp`
     - Other Linux: build `llama-server` from `https://github.com/ggml-org/llama.cpp`
     - Native Windows: unsupported directly — instruct the user to run inside **WSL2** and follow the Linux path.
2. **Install the `local-memory` binary**:
   ```bash
   # Prebuilt macOS/Linux binary (no Rust toolchain needed):
   curl --proto '=https' --tlsv1.2 -LsSf https://github.com/rajarshighoshal/local-memory/releases/latest/download/local-memory-installer.sh | sh

   # Fallback if Cargo is installed and prebuilt target is unavailable:
   cargo binstall -y local-memory || cargo install local-memory
   ```
   Resolve the **absolute path** to the installed binary (`BIN="$(command -v local-memory || true)"`, also checking `"$HOME/.local/bin/local-memory"` and `"$HOME/.cargo/bin/local-memory"`). Always write the absolute path into MCP config files so GUI apps and daemons with minimal `PATH` find it.
3. **Plug into all installed coding assistants (idempotent, non-destructive merge)**:
   Either run the repo's auto-wiring script (backs up modified configs as `.bak.<timestamp>`, preserves all existing `mcpServers` and unrelated keys, and skips uninstalled tools):
   ```bash
   curl -fsSL https://raw.githubusercontent.com/rajarshighoshal/local-memory/main/wire-memory-mcp.sh | bash
   ```
   Or merge entries manually for whichever assistants exist on disk (see [Client MCP Configuration](#client-mcp-configuration) below for exact per-client schemas; configure **`memory-global` only** on Claude Desktop because Desktop launches with working directory `/`).
4. **Verify end-to-end (read-only, zero junk test rows)**:
   Run a stdio JSON-RPC `initialize` + `memory_health` check against `"$BIN" global`:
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
   *(Optional model pre-warm)*: Call `memory_search` with `{"query": "setup check", "mode": "semantic", "limit": 1}` (or clone and run `./llama-embed.sh prefetch`) so the one-time 4.28 GB `Qwen3-Embedding-4B-Q8_0.gguf` download completes now rather than on the first real query. Finally, tell the user which active CLI/IDE sessions to restart so the newly registered `memory-global` and `memory-project` MCP tools load.

## Why `local-memory`

Coding agents start every session blank, and switching between Claude Code, Codex, Antigravity, or Cursor splits your project context across separate chat logs. Static markdown files (`CLAUDE.md`, `AGENTS.md`) inject every line into every prompt whether relevant or not, while cloud memory APIs send proprietary source discussions and architecture notes off your machine.

`local-memory` keeps a searchable knowledge base on local disk:

| Capability | Static `CLAUDE.md` / `AGENTS.md` | Cloud Memory APIs | `local-memory` |
|---|---|---|---|
| Network / cloud required | No | Yes (API key + remote DB) | **No** (100% loopback / air-gapped after model cache) |
| Runtime dependencies | None | SDK / network | **1 Rust binary + `llama-server`** |
| Retrieval | Full file loaded every turn | Vector / hybrid | **Vector KNN + FTS5 BM25 hybrid (RRF) + exact + graph** |
| Shared across all MCP clients | Manual file sync per tool | Per-account | **Shared SQLite WAL (`stdio` or loopback HTTP daemon)** |
| Idle RAM footprint | 0 MB | 0 MB | **~10 MB** (`llama-server` unloads after 5 min idle) |
| Fact updates & history | Manual edit | Varies | **Versioned supersession (`parent_id`, `superseded_by`)** |

## Core Features

- **Two-tier scoped storage**:
  - **Global memory** (`~/.config/local-memory/global.db`): user preferences, coding habits, and cross-project engineering lessons.
  - **Project memory** (`<repo-root>/.local-memory/project.db`): architecture decisions, bug root causes, benchmark outcomes, and repo conventions. Lives inside the project directory (gitignored) so it moves when you rename or move the folder.
- **Semantic, hybrid, and exact search**:
  - `semantic`: cosine KNN over `sqlite-vec` (`vec0`).
  - `hybrid` / `ranked`: Reciprocal Rank Fusion (RRF) combining vector KNN with FTS5 trigram BM25, so exact identifiers, function names, and error codes rank alongside conceptual matches.
  - `exact`: case-insensitive substring match with tag (`any`/`all`) and date (`after`/`before`) filters.
- **Zero-ceremony embedding lifecycle**:
  - `local-memory` lazy-starts `llama-server` on `127.0.0.1:11434` on the first embed call, verifies the cached GGUF via SHA-256 stamp, disables `llama-server`'s 8 GiB causal prompt cache (`--cache-ram 0`), and passes `--sleep-idle-seconds 300` so the embedding model unloads to **0 MB RSS** after 5 minutes of inactivity.
- **Association graph**: Weekly pairwise cosine consolidation builds edges between related memories (`connected` BFS, shortest `path`, `subgraph`, shared-neighbor link prediction `infer`, and unlinked semantic `suggest`).
- **Built-in automatic recall guidance**: Advertises concise, scope-aware MCP `ServerInfo.instructions` during `initialize` so connected agents recall and store durable facts without extra prompt boilerplate.
- **Self-maintaining**: Background weekly `VACUUM INTO` backups (90-day retention), `PRAGMA quick_check` + `optimize`, graph consolidation, and opt-in exponential salience eviction (`MCP_EVICTION_ENABLED=true`).
- **Stdio + Shared Authenticated HTTP Daemon**: Run per-client over `stdio` (`local-memory global` / `local-memory project`) or run one shared loopback Streamable HTTP daemon (`local-memory serve` on `127.0.0.1:11435` with constant-time Bearer token auth and MCP `roots/list` project anchoring).

## Zero-Network / Offline Operation

Once the embedding GGUF is present on disk, `local-memory` operates completely offline:

1. **No outbound traffic**: `local-memory` only connects to `127.0.0.1:11434` (`llama-server`). It loads the local GGUF file directly with `-m <path>` (verifying SHA-256 against the Hugging Face blob hash) rather than `llama.cpp`'s online `-hf` check.
2. **Loopback-enforced HTTP daemon**: `local-memory serve` refuses to bind non-loopback interfaces (`0.0.0.0` or LAN IPs are rejected at startup) and requires a `0600` regular non-symlink token file (32..4096 bytes).
3. **Air-gapped machines**: Copy any GGUF embedding model onto the machine and set `MEMORY_EMBED_MODEL_PATH=/path/to/model.gguf` and `MCP_EXTERNAL_EMBEDDING_DIM=<width>`.

## Quick Install

Prerequisite: [`llama-server`](https://github.com/ggml-org/llama.cpp) on `PATH` (for macOS: `brew install llama.cpp`).

### macOS & Linux

```bash
# Prebuilt binary via release installer
curl --proto '=https' --tlsv1.2 -LsSf https://github.com/rajarshighoshal/local-memory/releases/latest/download/local-memory-installer.sh | sh

# Or fetch prebuilt via cargo-binstall
cargo binstall local-memory

# Or compile from crates.io
cargo install local-memory
```

### Build & Auto-Wire From Source

```bash
git clone https://github.com/rajarshighoshal/local-memory.git
cd local-memory
./install.sh
./wire-memory-mcp.sh   # auto-configures Claude Code, Codex, Antigravity, Gemini CLI, omp, Claude Desktop
./doctor.sh            # verifies binary, embeddings, daemon, and SQLite integrity
```

*(Windows is supported via WSL using the Linux steps above.)*

## Client MCP Configuration

`./wire-memory-mcp.sh` configures installed assistants automatically. If configuring manually, `local-memory global` and `local-memory project` require no environment variables (`project` auto-detects the enclosing Git/project root):

### Claude Code

```bash
claude mcp add -s user memory-global -- local-memory global
claude mcp add -s user memory-project -- local-memory project
```

### Codex CLI (`~/.codex/config.toml`)

```toml
[mcp_servers.memory-global]
command = "local-memory"
args = ["global"]

[mcp_servers.memory-project]
command = "local-memory"
args = ["project"]
```

### Google Antigravity (`~/.gemini/config/mcp_config.json`) & Gemini CLI (`~/.gemini/settings.json`) & Cursor (`~/.cursor/mcp.json`)

```json
{
  "mcpServers": {
    "memory-global": {
      "command": "local-memory",
      "args": ["global"]
    },
    "memory-project": {
      "command": "local-memory",
      "args": ["project"]
    }
  }
}
```

### opencode (`~/.config/opencode/opencode.jsonc`)

```jsonc
{
  "mcp": {
    "memory-global": { "type": "local", "command": ["local-memory", "global"], "enabled": true },
    "memory-project": { "type": "local", "command": ["local-memory", "project"], "enabled": true }
  }
}
```

### Shared Loopback HTTP Daemon (Optional)

To serve multiple active clients from a single ~10 MB background process:

```bash
mkdir -p ~/.config/local-memory
head -c 32 /dev/urandom | base64 > ~/.config/local-memory/daemon.token
chmod 600 ~/.config/local-memory/daemon.token

local-memory serve --listen 127.0.0.1:11435 \
  --token-file ~/.config/local-memory/daemon.token
```

Connect Streamable HTTP MCP clients to `http://127.0.0.1:11435/mcp/global` and `http://127.0.0.1:11435/mcp/project` with `Authorization: Bearer <token>`. `/health` provides a loopback readiness check. The `/mcp/project` endpoint queries the client's MCP `roots/list`, anchors subdirectories to the enclosing repo root, and fails fast if `roots` is unsupported.

## MCP Tools Reference (8 Tools)

| Tool | Purpose |
|---|---|
| `memory_store` | Store an atomic fact with `metadata: {tags, type, ...}` (exact SHA-256 dedup + 24h cosine near-duplicate guard). |
| `memory_search` | Query memories via `semantic` (vector KNN), `hybrid` / `ranked` (KNN + FTS5 BM25 RRF), or `exact` substring, filtered by `tags` (`any`/`all`) and `after`/`before` dates. |
| `memory_list` | Paginated browse filtered by tags and `memory_type`. |
| `memory_update` | Update tags/type/metadata in place, or pass `versioned: true` with `updates.content` to supersede an outdated fact while preserving `parent_id` and `version` history. |
| `memory_delete` | Soft-delete by `content_hash` or tag/date filters (`dry_run: true` preview supported; unfiltered mass-delete is blocked). |
| `memory_graph` | Query the association graph: `connected`, `path`, `subgraph`, `infer` (shared neighbors), `suggest` (unlinked semantic neighbors). |
| `memory_health` | Database validation, memory counts, file size, and query latency stats. |
| `memory_stats` | Backend configuration and telemetry summary. |

## Embedding Models & Configuration

Default model: **Qwen3-Embedding-4B** (`GGUF Q8_0`, 4.28 GB, dim `2560`). To use a smaller model (for example `nomic-embed-text` at 768 dims or `bge-small` / `all-MiniLM` at 384 dims) or another OpenAI-compatible local server:

| Environment Variable | Default | Purpose |
|---|---|---|
| `MEMORY_EMBED_MODEL_PATH` | *(auto-resolved from HF cache)* | Explicit local `.gguf` file path for offline / air-gapped use |
| `MEMORY_EMBED_REPO` | `Qwen/Qwen3-Embedding-4B-GGUF:Q8_0` | Hugging Face repo:quant selector for cache lookup / initial download |
| `MEMORY_EMBED_IDLE_SECS` | `300` | Seconds of inactivity before `llama-server` exits to free RAM (`0` keeps warm) |
| `MCP_EXTERNAL_EMBEDDING_URL` | `http://127.0.0.1:11434/v1/embeddings` | OpenAI-compatible embeddings endpoint |
| `MCP_EXTERNAL_EMBEDDING_MODEL` | `qwen3-embedding-4b` | Model identifier stamped into memory provenance metadata |
| `MCP_EXTERNAL_EMBEDDING_DIM` | `2560` | Vector width for newly created databases (existing DBs keep their width) |
| `MCP_RECENCY_HALFLIFE_DAYS` | `0` *(off)* | Optional exponential recency decay on search relevance |
| `MCP_EVICTION_ENABLED` | `false` | Opt-in weekly soft-eviction of old, unaccessed low-salience memories |

## FAQ

**Does `local-memory` send any code or memories over the internet?**
No. SQLite runs in-process and embeddings run against `127.0.0.1:11434` (`llama.cpp`). Only the initial model fetch touches Hugging Face unless you point `MCP_EXTERNAL_EMBEDDING_URL` at a remote host yourself.

**How much RAM does it use?**
The `local-memory` Rust process uses ~4 to 10 MB RSS. When an embedding is requested, `llama-server` loads the GGUF model (~4.8 GB for Qwen3-Embedding-4B Q8_0, or <500 MB if configured with a small 384/768-dim GGUF) and automatically unloads back to 0 MB after 5 minutes of idle time (`MEMORY_EMBED_IDLE_SECS=300`).

**Can multiple coding agents read and write memories at the same time?**
Yes. Both `stdio` instances and `local-memory serve` open SQLite in WAL mode with `busy_timeout=5000` and atomic directory locks around weekly maintenance.

## Project Layout

| Path | Purpose |
|---|---|
| `rust-memory/` | Self-contained Rust MCP server crate (`local-memory`) and `DESIGN.md` |
| `wire-memory-mcp.sh` | Idempotently configures all installed coding assistants on macOS/Linux |
| `install.sh`, `configs/` | Build, model prefetch, and per-CLI config snippets |
| `doctor.sh` | Health check for binary, embedding endpoint, HTTP daemon, SQLite integrity, and graph edges |
| `llama-embed.sh`, `embed-suspend.sh`, `embed-resume.sh` | Manual lifecycle & temporary VRAM/RAM suspend helpers for `llama-server` |
| `backup-memory.sh`, `maintain-memory.sh` | On-demand `VACUUM INTO` backup and SQLite optimization helpers |
| `llms.txt` | Concise machine-readable project specification for LLM indexing and coding agents |

## Development

```bash
cd rust-memory
cargo build --release
cargo test
cargo clippy --all-targets -- -D warnings
```

## License

[MIT](LICENSE) © Rajarshi Ghoshal
