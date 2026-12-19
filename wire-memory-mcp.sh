#!/usr/bin/env bash
# wire-memory-mcp.sh — Idempotently wire opencode-memory into all installed
# coding assistants on this machine (omp, Antigravity/agy, Claude Code, Codex,
# Gemini CLI, Claude Desktop, plus opencode/Kimi when installed) and install
# the local progressive-disclosure skill into ~/.agents/skills/opencode-memory.
#
# Safe to re-run: preserves unrelated settings, skips uninstalled assistants,
# and only writes (with a backup) when a config file actually changes.
set -euo pipefail

SCRIPT_DIR="$(cd -P "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

# ---- 1. Locate the freshest opencode-memory binary (prefer ~/.local/bin) ----
BIN=""
for candidate in \
  "${OPENCODE_MEMORY_BIN:-}" \
  "$HOME/.local/bin/opencode-memory" \
  "$SCRIPT_DIR/rust-memory/target/release/opencode-memory" \
  "$(command -v opencode-memory 2>/dev/null || true)" \
  "$HOME/.cargo/bin/opencode-memory"
do
  if [[ -n "$candidate" && -x "$candidate" ]]; then
    BIN="$candidate"
    break
  fi
done

if [[ -z "$BIN" ]]; then
  echo "ERROR: opencode-memory binary not found. Build it first:" >&2
  echo "  (cd \"$SCRIPT_DIR/rust-memory\" && cargo build --release)" >&2
  exit 1
fi
echo "Using binary: $BIN"

# ---- 2. Update JSON/TOML configs idempotently via Python --------------------
BIN="$BIN" SCRIPT_DIR="$SCRIPT_DIR" python3 - <<'PY'
import json, os, re, shutil, time

home = os.path.expanduser("~")
bin_path = os.environ["BIN"]
script_dir = os.environ["SCRIPT_DIR"]
ts = int(time.time())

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

# 1. omp (oh-my-pi) — uses shared HTTP daemon when daemon.token exists, else stdio
omp_dir = os.path.join(home, ".omp/agent")
if os.path.isdir(omp_dir) or has_cmd("omp", [os.path.join(home, ".bun/bin/omp")]):
    omp_mcp = os.path.join(omp_dir, "mcp.json")
    cfg = load_json_or_empty(omp_mcp)
    cfg.setdefault("$schema", "https://raw.githubusercontent.com/can1357/oh-my-pi/main/packages/coding-agent/src/config/mcp-schema.json")
    servers = cfg.setdefault("mcpServers", {})
    token_file = os.path.join(home, ".config/opencode/memory/daemon.token")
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

# 2. Antigravity (agy) — ~/.gemini/config/mcp_config.json (stdio auto-anchors project CWD)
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
    # Strip any existing [mcp_servers.memory-global*] / [mcp_servers.memory-project*] blocks cleanly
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

# 6. Claude Desktop (Cowork) — global scope ONLY (Desktop app has CWD '/', not a repo)
claude_desktop_cfg = os.path.join(home, "Library/Application Support/Claude/claude_desktop_config.json")
if os.path.isdir("/Applications/Claude.app") or os.path.isfile(claude_desktop_cfg):
    cfg = load_json_or_empty(claude_desktop_cfg)
    servers = cfg.setdefault("mcpServers", {})
    servers["memory-global"] = dict(stdio_global)
    write_json_if_changed(claude_desktop_cfg, cfg, "Claude Desktop (global only)")

# 7. Kimi CLI (only if installed)
kimi_cfg = os.path.join(home, ".kimi/mcp.json")
if os.path.isfile(kimi_cfg) or has_cmd("kimi"):
    cfg = load_json_or_empty(kimi_cfg)
    servers = cfg.setdefault("mcpServers", {})
    servers["memory-global"] = dict(stdio_global)
    servers["memory-project"] = dict(stdio_project)
    write_json_if_changed(kimi_cfg, cfg, "Kimi CLI")

# 8. Shared progressive-disclosure skill (~/.agents/skills/opencode-memory)
skill_src = os.path.join(script_dir, "agensi/opencode-memory")
skill_dst = os.path.join(home, ".agents/skills/opencode-memory")
if os.path.isfile(os.path.join(skill_src, "SKILL.md")):
    os.makedirs(os.path.dirname(skill_dst), exist_ok=True)
    if os.path.isdir(skill_dst):
        shutil.rmtree(skill_dst)
    shutil.copytree(skill_src, skill_dst)
    print(f"[installed] Shared agent skill: {skill_dst}")
PY
