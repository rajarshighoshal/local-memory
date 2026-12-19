#!/usr/bin/env bash
# wire-memory-mcp.sh — Idempotently wire local-memory into all installed
# coding assistants on macOS/Linux:
#   1. MCP server entries (memory-global + memory-project)
#   2. Auto-allow permissions for non-destructive memory tools (memory_delete stays gated)
#   3. Fast (<5ms, read-only SQLite) SessionStart startup hooks (Claude Code + Antigravity)
#   4. Concise 3-line ## Memory global rule (CLAUDE.md, Codex AGENTS.md, GEMINI.md)
#
# Works both from a local checkout (`./wire-memory-mcp.sh`) and piped over
# curl (`curl -fsSL https://raw.githubusercontent.com/rajarshighoshal/local-memory/main/wire-memory-mcp.sh | bash`).
# Safe to re-run: preserves unrelated settings, skips uninstalled assistants,
# and only writes (with a backup) when a config file actually changes.
set -euo pipefail

SCRIPT_DIR=""
if [[ -n "${BASH_SOURCE[0]:-}" && -f "${BASH_SOURCE[0]}" ]]; then
  SCRIPT_DIR="$(cd -P "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
fi

# ---- 1. Locate the freshest local-memory binary -----------------------------
BIN=""
candidates=(
  "${LOCAL_MEMORY_BIN:-}"
  "$HOME/.local/bin/local-memory"
)
[[ -n "$SCRIPT_DIR" ]] && candidates+=("$SCRIPT_DIR/rust-memory/target/release/local-memory")
candidates+=(
  "$(command -v local-memory 2>/dev/null || true)"
  "$HOME/.cargo/bin/local-memory"
)

for candidate in "${candidates[@]}"; do
  if [[ -n "$candidate" && -x "$candidate" ]]; then
    BIN="$candidate"
    break
  fi
done

if [[ -z "$BIN" ]]; then
  echo "ERROR: local-memory binary not found on PATH, ~/.local/bin, or ~/.cargo/bin." >&2
  echo "Install it first with:" >&2
  echo "  curl --proto '=https' --tlsv1.2 -LsSf https://github.com/rajarshighoshal/local-memory/releases/latest/download/local-memory-installer.sh | sh" >&2
  echo "  # or: cargo install local-memory" >&2
  exit 1
fi
echo "Using binary: $BIN"

# ---- 2. Update MCP configs, permissions, hooks, and global rules ------------
BIN="$BIN" python3 - <<'PY'
import json, os, re, shlex, shutil, sys, time

home = os.path.expanduser("~")
bin_path = os.environ["BIN"]
quoted_bin = shlex.quote(bin_path)
ts = int(time.time())
is_macos = sys.platform == "darwin"

SAFE_TOOLS = [
    "memory_search",
    "memory_list",
    "memory_store",
    "memory_update",
    "memory_graph",
    "memory_health",
    "memory_stats",
]
SCOPES = ["memory-global", "memory-project"]

MEMORY_RULE_BLOCK = (
    "## Memory\n"
    "memory-global = who the user is, cross-project facts and preferences.\n"
    "memory-project = this repo's decisions, root causes, experiment settings, run outcomes.\n"
    "Search before non-trivial work or storing; supersede outdated facts (`versioned: true`) instead of saving duplicates.\n"
)

def load_json_or_empty(path):
    if not os.path.isfile(path) or os.path.getsize(path) == 0:
        return {}
    with open(path, "r", encoding="utf-8") as f:
        return json.load(f)

def write_text_if_changed(path, new_txt, label):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    old_txt = ""
    if os.path.isfile(path):
        with open(path, "r", encoding="utf-8", errors="replace") as f:
            old_txt = f.read()
    if old_txt == new_txt:
        print(f"[unchanged] {label}: {path}")
        return
    if os.path.isfile(path) and os.path.getsize(path) > 0:
        shutil.copy2(path, f"{path}.bak.{ts}")
    with open(path, "w", encoding="utf-8") as f:
        f.write(new_txt)
    print(f"[wired]     {label}: {path}")

def write_json_if_changed(path, data, label):
    write_text_if_changed(path, json.dumps(data, indent=2) + "\n", label)

def ensure_memory_rule(path, label):
    old_txt = ""
    if os.path.isfile(path):
        with open(path, "r", encoding="utf-8", errors="replace") as f:
            old_txt = f.read()
    if "memory-global" in old_txt and "memory-project" in old_txt:
        print(f"[unchanged] {label}: {path}")
        return
    new_txt = (old_txt.rstrip() + "\n\n" + MEMORY_RULE_BLOCK) if old_txt.strip() else MEMORY_RULE_BLOCK
    write_text_if_changed(path, new_txt, label)

def append_unique(lst, items):
    existing = set(lst)
    for item in items:
        if item not in existing:
            lst.append(item)
            existing.add(item)

def has_cmd(name, extra_paths=()):
    for p in extra_paths:
        if os.path.lexists(p):
            return True
    for d in os.environ.get("PATH", "").split(os.pathsep):
        if d and os.path.isfile(os.path.join(d, name)) and os.access(os.path.join(d, name), os.X_OK):
            return True
    return False

stdio_global = {"command": bin_path, "args": ["global"]}
stdio_project = {"command": bin_path, "args": ["project"]}

token_file = os.path.join(home, ".config/local-memory/daemon.token")
if not os.path.isfile(token_file):
    legacy_token = os.path.join(home, ".config/opencode/memory/daemon.token")
    if os.path.isfile(legacy_token):
        token_file = legacy_token

# 1. omp (oh-my-pi) — uses shared HTTP daemon when daemon.token exists, else stdio
omp_dir = os.path.join(home, ".omp/agent")
if os.path.isdir(omp_dir) or has_cmd("omp", [os.path.join(home, ".bun/bin/omp")]):
    omp_mcp = os.path.join(omp_dir, "mcp.json")
    cfg = load_json_or_empty(omp_mcp)
    cfg.setdefault("$schema", "https://raw.githubusercontent.com/can1357/oh-my-pi/main/packages/coding-agent/src/config/mcp-schema.json")
    servers = cfg.setdefault("mcpServers", {})
    if os.path.isfile(token_file):
        token = open(token_file, "r", encoding="utf-8").read().strip()
        servers["memory-global"] = {
            "type": "http",
            "url": "http://127.0.0.1:11435/mcp/global",
            "headers": {"Authorization": f"Bearer {token}"},
            "timeout": 60000,
        }
        servers["memory-project"] = {
            "type": "http",
            "url": "http://127.0.0.1:11435/mcp/project",
            "headers": {"Authorization": f"Bearer {token}"},
            "timeout": 60000,
        }
    else:
        servers["memory-global"] = dict(stdio_global)
        servers["memory-project"] = dict(stdio_project)
    write_json_if_changed(omp_mcp, cfg, "omp MCP")
    ensure_memory_rule(os.path.join(omp_dir, "AGENTS.md"), "omp AGENTS.md")

# 2. Antigravity (agy) — MCP config + permissions.allow + SessionStart hooks.json
agy_cfg_path = os.path.join(home, ".gemini/config/mcp_config.json")
agy_cli_dir = os.path.join(home, ".gemini/antigravity-cli")
if os.path.isfile(agy_cfg_path) or os.path.isdir(agy_cli_dir) or has_cmd("agy", [os.path.join(home, ".local/bin/agy")]):
    cfg = load_json_or_empty(agy_cfg_path)
    servers = cfg.setdefault("mcpServers", {})
    servers["memory-global"] = dict(stdio_global)
    servers["memory-project"] = dict(stdio_project)
    write_json_if_changed(agy_cfg_path, cfg, "Antigravity MCP")

    # Auto-allow non-destructive memory tools in Antigravity CLI settings (memory_delete stays Ask)
    agy_settings_path = os.path.join(agy_cli_dir, "settings.json")
    if os.path.isdir(agy_cli_dir) or os.path.isfile(agy_settings_path):
        s_cfg = load_json_or_empty(agy_settings_path)
        perms = s_cfg.setdefault("permissions", {})
        allow = perms.setdefault("allow", [])
        append_unique(allow, [f"mcp({sc}/{tool})" for sc in SCOPES for tool in SAFE_TOOLS])
        write_json_if_changed(agy_settings_path, s_cfg, "Antigravity permissions")

    # Fast (<5ms) SessionStart startup context hook in ~/.gemini/config/hooks.json
    agy_hooks_path = os.path.join(home, ".gemini/config/hooks.json")
    h_cfg = load_json_or_empty(agy_hooks_path)
    h_cfg["local-memory-context"] = {
        "SessionStart": [
            {
                "type": "command",
                "command": f"{quoted_bin} hook agy",
                "timeout": 5,
            }
        ]
    }
    write_json_if_changed(agy_hooks_path, h_cfg, "Antigravity SessionStart hook")

# 3. Claude Code CLI — ~/.claude.json MCP + ~/.claude/settings.json permissions & hook + ~/.claude/CLAUDE.md
claude_json = os.path.join(home, ".claude.json")
claude_dir = os.path.join(home, ".claude")
if os.path.isfile(claude_json) or os.path.isdir(claude_dir) or has_cmd("claude", [os.path.join(home, ".local/bin/claude")]):
    cfg = load_json_or_empty(claude_json)
    servers = cfg.setdefault("mcpServers", {})
    servers["memory-global"] = {"type": "stdio", "command": bin_path, "args": ["global"]}
    servers["memory-project"] = {"type": "stdio", "command": bin_path, "args": ["project"]}
    write_json_if_changed(claude_json, cfg, "Claude Code MCP")

    claude_settings_path = os.path.join(claude_dir, "settings.json")
    c_settings = load_json_or_empty(claude_settings_path)
    c_perms = c_settings.setdefault("permissions", {})
    c_allow = c_perms.setdefault("allow", [])
    append_unique(c_allow, [f"mcp__{sc}__{tool}" for sc in SCOPES for tool in SAFE_TOOLS])

    c_hooks = c_settings.setdefault("hooks", {})
    sess_list = c_hooks.setdefault("SessionStart", [])
    hook_cmd = f"{quoted_bin} hook claude"
    # Remove any prior local-memory / opencode-memory SessionStart entry cleanly
    filtered = []
    for entry in sess_list:
        if isinstance(entry, dict):
            sub = [
                h for h in entry.get("hooks", [])
                if not ("hook claude" in str(h.get("command", "")) and ("local-memory" in str(h.get("command", "")) or "opencode-memory" in str(h.get("command", ""))))
            ]
            if sub:
                new_entry = dict(entry)
                new_entry["hooks"] = sub
                filtered.append(new_entry)
        else:
            filtered.append(entry)
    filtered.append({
        "matcher": "",
        "hooks": [{"type": "command", "command": hook_cmd, "timeout": 5}],
    })
    c_hooks["SessionStart"] = filtered
    write_json_if_changed(claude_settings_path, c_settings, "Claude Code permissions & hook")
    ensure_memory_rule(os.path.join(claude_dir, "CLAUDE.md"), "Claude Code CLAUDE.md")

# 4. Codex CLI — ~/.codex/config.toml + ~/.codex/AGENTS.md
codex_dir = os.path.join(home, ".codex")
codex_toml = os.path.join(codex_dir, "config.toml")
if os.path.isdir(codex_dir) or has_cmd("codex", [os.path.join(home, ".local/bin/codex")]):
    os.makedirs(codex_dir, exist_ok=True)
    old_toml = open(codex_toml, "r", encoding="utf-8").read() if os.path.isfile(codex_toml) else ""
    pattern = re.compile(
        r"(?ms)^\[mcp_servers\.memory-(?:global|project)(?:\.env)?\]\n.*?(?=^\[|\Z)"
    )
    cleaned = pattern.sub("", old_toml).rstrip()
    block = (
        f'[mcp_servers.memory-global]\ncommand = "{bin_path}"\nargs = ["global"]\n\n'
        f'[mcp_servers.memory-project]\ncommand = "{bin_path}"\nargs = ["project"]\n'
    )
    new_toml = (cleaned + "\n\n" + block) if cleaned else block
    write_text_if_changed(codex_toml, new_toml, "Codex CLI MCP")
    ensure_memory_rule(os.path.join(codex_dir, "AGENTS.md"), "Codex CLI AGENTS.md")

# 5. Gemini CLI — ~/.gemini/settings.json + ~/.gemini/GEMINI.md
gemini_settings = os.path.join(home, ".gemini/settings.json")
if os.path.isfile(gemini_settings) or has_cmd("gemini", ["/opt/homebrew/bin/gemini"]):
    cfg = load_json_or_empty(gemini_settings)
    servers = cfg.setdefault("mcpServers", {})
    servers["memory-global"] = dict(stdio_global)
    servers["memory-project"] = dict(stdio_project)
    write_json_if_changed(gemini_settings, cfg, "Gemini CLI MCP")
    ensure_memory_rule(os.path.join(home, ".gemini/GEMINI.md"), "Gemini CLI GEMINI.md")

# 6. Cursor — ~/.cursor/mcp.json (only if Cursor is installed)
cursor_dir = os.path.join(home, ".cursor")
cursor_mcp = os.path.join(cursor_dir, "mcp.json")
if os.path.isdir(cursor_dir) or os.path.isdir("/Applications/Cursor.app") or has_cmd("cursor"):
    cfg = load_json_or_empty(cursor_mcp)
    servers = cfg.setdefault("mcpServers", {})
    servers["memory-global"] = dict(stdio_global)
    servers["memory-project"] = dict(stdio_project)
    write_json_if_changed(cursor_mcp, cfg, "Cursor MCP")

# 7. Windsurf — ~/.codeium/windsurf/mcp_config.json (only if Windsurf is installed)
windsurf_dir = os.path.join(home, ".codeium/windsurf")
windsurf_mcp = os.path.join(windsurf_dir, "mcp_config.json")
if os.path.isdir(windsurf_dir) or os.path.isdir("/Applications/Windsurf.app") or has_cmd("windsurf"):
    cfg = load_json_or_empty(windsurf_mcp)
    servers = cfg.setdefault("mcpServers", {})
    servers["memory-global"] = dict(stdio_global)
    servers["memory-project"] = dict(stdio_project)
    write_json_if_changed(windsurf_mcp, cfg, "Windsurf MCP")

# 8. opencode — ~/.config/opencode/opencode.json (MCP + non-delete tool allow permissions)
opencode_json = os.path.join(home, ".config/opencode/opencode.json")
opencode_jsonc = os.path.join(home, ".config/opencode/opencode.jsonc")
if (os.path.isfile(opencode_json) or has_cmd("opencode")) and not os.path.isfile(opencode_jsonc):
    cfg = load_json_or_empty(opencode_json)
    mcp = cfg.setdefault("mcp", {})
    mcp["memory-global"] = {"type": "local", "command": [bin_path, "global"], "enabled": True}
    mcp["memory-project"] = {"type": "local", "command": [bin_path, "project"], "enabled": True}
    perm = cfg.setdefault("permission", {})
    for sc in SCOPES:
        for tool in SAFE_TOOLS:
            perm.setdefault(f"{sc}_{tool}", "allow")
        perm.setdefault(f"{sc}_memory_delete", "ask")
    write_json_if_changed(opencode_json, cfg, "opencode MCP & permissions")

# 9. Claude Desktop (Cowork) — global scope ONLY (Desktop app runs with CWD '/')
claude_desktop_cfg = (
    os.path.join(home, "Library/Application Support/Claude/claude_desktop_config.json")
    if is_macos
    else os.path.join(home, ".config/Claude/claude_desktop_config.json")
)
if (is_macos and os.path.isdir("/Applications/Claude.app")) or os.path.isfile(claude_desktop_cfg):
    cfg = load_json_or_empty(claude_desktop_cfg)
    servers = cfg.setdefault("mcpServers", {})
    servers["memory-global"] = dict(stdio_global)
    write_json_if_changed(claude_desktop_cfg, cfg, "Claude Desktop MCP (global only)")

# 10. Kimi CLI (only if installed)
kimi_cfg = os.path.join(home, ".kimi/mcp.json")
if os.path.isfile(kimi_cfg) or has_cmd("kimi"):
    cfg = load_json_or_empty(kimi_cfg)
    servers = cfg.setdefault("mcpServers", {})
    servers["memory-global"] = dict(stdio_global)
    servers["memory-project"] = dict(stdio_project)
    write_json_if_changed(kimi_cfg, cfg, "Kimi CLI MCP")
PY
