#!/usr/bin/env bash
# Suspend the embedding lane so a large local model can load. Unloads any
# launchd KeepAlive watchdog FIRST (otherwise launchd respawns it immediately),
# kills stray watchdog instances, then TERM→KILL on every llama-server on :11434.
# Fail-closed semantics: non-zero exit means the lane is not safe to load into.
set -uo pipefail

STAMP="/tmp/llama-embed-watchdog.suspended"
PORT="${MEMORY_EMBED_PORT:-11434}"

for PLIST in \
  "$HOME/Library/LaunchAgents/ai.local-memory.llama-embed-watchdog.plist" \
  "$HOME/Library/LaunchAgents/ai.opencode.llama-embed-watchdog.plist"
do
  if [[ "$(uname)" == "Darwin" && -f "$PLIST" ]] && launchctl list 2>/dev/null | grep -q "llama-embed-watchdog"; then
    launchctl unload "$PLIST" 2>/dev/null || true
    printf '%s\n' "$PLIST" > "$STAMP"
  fi
done

for WD_PID in $(pgrep -f "llama-embed-watchdog" || true); do
  kill -TERM "$WD_PID" 2>/dev/null || true
done
sleep 1
for WD_PID in $(pgrep -f "llama-embed-watchdog" || true); do
  kill -KILL "$WD_PID" 2>/dev/null || true
done

PIDS=$(pgrep -f "llama-server.*${PORT}" || true)
if [[ -z "$PIDS" ]]; then
  echo "embed: not running (nothing to suspend)"
  exit 0
fi
for PID in $PIDS; do kill -TERM "$PID" 2>/dev/null || true; done
for _ in $(seq 1 40); do
  pgrep -f "llama-server.*${PORT}" >/dev/null || break
  sleep 0.25
done
if pgrep -f "llama-server.*${PORT}" >/dev/null; then
  for PID in $(pgrep -f "llama-server.*${PORT}" || true); do kill -KILL "$PID" 2>/dev/null || true; done
  sleep 1
fi
if pgrep -f "llama-server.*${PORT}" >/dev/null; then
  echo "embed: failed to stop even with SIGKILL" >&2
  exit 1
fi
echo "embed: suspended (watchdogs + llama-server on :${PORT} stopped)"
