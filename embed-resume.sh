#!/usr/bin/env bash
# Resume the embedding lane after a large local model unloads.
# Reloads the launchd watchdog only if embed-suspend.sh unloaded it; otherwise
# opencode-memory lazy-starts llama-server on the next embed call (with
# --sleep-idle-seconds 300 so idle memory automatically unloads).
set -uo pipefail

PLIST="$HOME/Library/LaunchAgents/ai.opencode.llama-embed-watchdog.plist"
STAMP="/tmp/llama-embed-watchdog.suspended"
PORT="${MEMORY_EMBED_PORT:-11434}"

if [[ -f "$STAMP" ]]; then
  rm -f "$STAMP"
  if [[ "$(uname)" == "Darwin" && -f "$PLIST" ]]; then
    launchctl load "$PLIST" 2>/dev/null || true
    echo "embed: launchd watchdog reloaded"
    exit 0
  fi
fi

if pgrep -f "llama-server.*${PORT}" >/dev/null; then
  echo "embed: server already running on :${PORT}"
else
  echo "embed: ready (opencode-memory will lazy-start llama-server on next embed call)"
fi
