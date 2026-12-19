#!/usr/bin/env bash
# wire-memory-mcp.sh — Idempotently wire local-memory into all installed
# coding assistants on macOS/Linux (Claude Code, Codex, Antigravity/agy,
# Gemini CLI, Cursor, Windsurf, omp, opencode, Kimi CLI, Claude Desktop).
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

# ---- 2. Update JSON/TOML configs idempotently via Python --------------------
BIN="$BIN" python3 - <<'PY'
import json, os, re, shutil, sys, time

home = os.path.expanduser("~")
bin_path = os.environ["BIN"]
ts = int(time.time())
is_macos = sys.platform == "darwin"

def load_json_or_empty(path):
    if not os.path.isfile(path) or os.path.getsize(path) == 0:
        return {}
    with open(path, "r", encoding="utf-8") as f:
        return json.load(f)

def write_json_if_changed(path, data, label):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    new_txt = json.dumps(data, indent=2) + "\n"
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
    write_json_if_changed(omp_mcp, cfg, "omp (oh-my-pi)")

# 2. Antigravity (agy) — ~/.gemini/config/mcp_config.json
agy_cfg_path = os.path.join(home, ".gemini/config/mcp_config.json")
if os.path.isfile(agy_cfg_path) or os.path.isdir(os.path.join(home, ".gemini/antigravity-cli")) or has_cmd("agy", [os.path.join(home, ".local/bin/agy")]):
    cfg = load_json_or_empty(agy_cfg_path)
    servers = cfg.setdefault("mcpServers", {})
    servers["memory-global"] = dict(stdio_global)
    servers["memory-project"] = dict(stdio_project)
    write_json_if_changed(agy_cfg_path, cfg, "Antigravity (agy)")

# 3. Claude Code CLI — ~/.claude.json
claude_json = os.path.join(home, ".claude.json")
if os.path.isfile(claude_json) or has_cmd("claude", [os.path.join(home, ".local/bin/claude")]):
    cfg = load_json_or_empty(claude_json)
    servers = cfg.setdefault("mcpServers", {})
    servers["memory-global"] = {"type": "stdio", "command": bin_path, "args": ["global"]}
    servers["memory-project"] = {"type": "stdio", "command": bin_path, "args": ["project"]}
    write_json_if_changed(claude_json, cfg, "Claude Code CLI")

# 4. Codex CLI — ~/.codex/config.toml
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
    if new_toml == old_toml:
        print(f"[unchanged] Codex CLI: {codex_toml}")
    else:
        if os.path.isfile(codex_toml) and os.path.getsize(codex_toml) > 0:
            shutil.copy2(codex_toml, f"{codex_toml}.bak.{ts}")
        with open(codex_toml, "w", encoding="utf-8") as f:
            f.write(new_toml)
        print(f"[wired]     Codex CLI: {codex_toml}")

# 5. Gemini CLI — ~/.gemini/settings.json
gemini_settings = os.path.join(home, ".gemini/settings.json")
if os.path.isfile(gemini_settings) or has_cmd("gemini", ["/opt/homebrew/bin/gemini"]):
    cfg = load_json_or_empty(gemini_settings)
    servers = cfg.setdefault("mcpServers", {})
    servers["memory-global"] = dict(stdio_global)
    servers["memory-project"] = dict(stdio_project)
    write_json_if_changed(gemini_settings, cfg, "Gemini CLI")

# 6. Cursor — ~/.cursor/mcp.json (only if Cursor is installed)
cursor_dir = os.path.join(home, ".cursor")
cursor_mcp = os.path.join(cursor_dir, "mcp.json")
if os.path.isdir(cursor_dir) or os.path.isdir("/Applications/Cursor.app") or has_cmd("cursor"):
    cfg = load_json_or_empty(cursor_mcp)
    servers = cfg.setdefault("mcpServers", {})
    servers["memory-global"] = dict(stdio_global)
    servers["memory-project"] = dict(stdio_project)
    write_json_if_changed(cursor_mcp, cfg, "Cursor")

# 7. Windsurf — ~/.codeium/windsurf/mcp_config.json (only if Windsurf is installed)
windsurf_dir = os.path.join(home, ".codeium/windsurf")
windsurf_mcp = os.path.join(windsurf_dir, "mcp_config.json")
if os.path.isdir(windsurf_dir) or os.path.isdir("/Applications/Windsurf.app") or has_cmd("windsurf"):
    cfg = load_json_or_empty(windsurf_mcp)
    servers = cfg.setdefault("mcpServers", {})
    servers["memory-global"] = dict(stdio_global)
    servers["memory-project"] = dict(stdio_project)
    write_json_if_changed(windsurf_mcp, cfg, "Windsurf")

# 8. opencode — ~/.config/opencode/opencode.json (only if opencode is installed; skip .jsonc with comments)
opencode_json = os.path.join(home, ".config/opencode/opencode.json")
opencode_jsonc = os.path.join(home, ".config/opencode/opencode.jsonc")
if (os.path.isfile(opencode_json) or has_cmd("opencode")) and not os.path.isfile(opencode_jsonc):
    cfg = load_json_or_empty(opencode_json)
    mcp = cfg.setdefault("mcp", {})
    mcp["memory-global"] = {"type": "local", "command": [bin_path, "global"], "enabled": True}
    mcp["memory-project"] = {"type": "local", "command": [bin_path, "project"], "enabled": True}
    write_json_if_changed(opencode_json, cfg, "opencode")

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
    write_json_if_changed(claude_desktop_cfg, cfg, "Claude Desktop (global only)")

# 10. Kimi CLI (only if installed)
kimi_cfg = os.path.join(home, ".kimi/mcp.json")
if os.path.isfile(kimi_cfg) or has_cmd("kimi"):
    cfg = load_json_or_empty(kimi_cfg)
    servers = cfg.setdefault("mcpServers", {})
    servers["memory-global"] = dict(stdio_global)
    servers["memory-project"] = dict(stdio_project)
    write_json_if_changed(kimi_cfg, cfg, "Kimi CLI")
PY
