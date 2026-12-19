#!/usr/bin/env bash
set -euo pipefail

if [[ -z "${GLOBAL_DB:-}" ]]; then
  [[ -f "$HOME/.config/local-memory/global.db" || ! -f "$HOME/.config/opencode/memory/global.db" ]] \
    && GLOBAL_DB="$HOME/.config/local-memory/global.db" \
    || GLOBAL_DB="$HOME/.config/opencode/memory/global.db"
fi
if [[ -z "${PROJECT_DB:-}" ]]; then
  [[ -f "./.local-memory/project.db" || ! -f "./.opencode-memory/project.db" ]] \
    && PROJECT_DB="./.local-memory/project.db" \
    || PROJECT_DB="./.opencode-memory/project.db"
fi

maintain_one() {
  local label="$1"
  local db_path="$2"

  if [[ ! -f "$db_path" ]]; then
    echo "[SKIP] $label missing: $db_path"
    return 0
  fi

  if ! command -v sqlite3 >/dev/null 2>&1; then
    echo "[FAIL] sqlite3 not found" >&2
    return 1
  fi

  local db_dir backup_dir backup_path escaped_path qc
  db_dir="$(cd "$(dirname "$db_path")" && pwd)"
  backup_dir="$db_dir/backups"
  mkdir -p "$backup_dir"
  backup_path="$backup_dir/${label}-pre-maintenance-$(date +%Y%m%d-%H%M%S).db"
  escaped_path="${backup_path//\'/\'\'}"

  sqlite3 "$db_path" "PRAGMA busy_timeout=5000; VACUUM INTO '$escaped_path';"
  qc="$(sqlite3 "$db_path" 'PRAGMA quick_check;' 2>/dev/null || true)"
  if [[ "$qc" != "ok" ]]; then
    echo "[FAIL] $label quick_check failed: ${qc:-no output}" >&2
    echo "[INFO] backup kept at: $backup_path" >&2
    return 1
  fi

  sqlite3 "$db_path" 'PRAGMA optimize;'
  echo "[OK] $label maintained: $db_path"
  echo "[OK] $label backup: $backup_path"
}

maintain_one global "$GLOBAL_DB"
maintain_one project "$PROJECT_DB"
