//! Direct CLI subcommands (`search`, `store`, `list`, `status`, `hook`) so
//! developers, shell scripts, and fast `<5ms` `SessionStart` hooks can read and
//! write memories without spinning up an MCP client session.

use std::io::Read;
use std::path::{Path, PathBuf};

use rusqlite::Connection;

use crate::config::{Config, Scope};
use crate::embed::EmbedClient;
use crate::format;
use crate::models::{normalize_tags, split_tag_string, SearchMode, TagMatch};
use crate::storage::{
    register_vec_extension, ListQuery, SearchQuery, Storage, StoreArgs, StoreOutcome,
};

/// Resolve a `Config` for CLI commands, allowing an optional `--cwd <dir>`
/// override when resolving project scope.
fn config_for_cli(scope: Scope, cwd_override: Option<&Path>) -> anyhow::Result<Config> {
    let mut cfg = Config::from_env(scope)?;
    if scope == Scope::Project {
        if let Some(cwd) = cwd_override {
            if std::env::var_os("MCP_MEMORY_SQLITE_PATH").is_none() {
                let root = Config::find_project_root(cwd);
                cfg.db_path = Config::resolve_project_db_path(&root);
            }
        }
    }
    Ok(cfg)
}

/// Dispatch CLI subcommands. Returns `Ok(true)` if `argv[1]` matched a CLI
/// subcommand and was handled, or `Ok(false)` to fall through to MCP serving.
pub async fn try_dispatch(argv: &[String]) -> anyhow::Result<bool> {
    match argv.get(1).map(String::as_str) {
        Some("search") => {
            cmd_search(&argv[2..]).await?;
            Ok(true)
        }
        Some("store") | Some("remember") => {
            cmd_store(&argv[2..]).await?;
            Ok(true)
        }
        Some("list") => {
            cmd_list(&argv[2..])?;
            Ok(true)
        }
        Some("status") => {
            cmd_status(&argv[2..]).await?;
            Ok(true)
        }
        Some("hook") => {
            cmd_hook(&argv[2..])?;
            Ok(true)
        }
        Some("--version") | Some("-V") | Some("version") => {
            println!("local-memory {}", env!("CARGO_PKG_VERSION"));
            Ok(true)
        }
        Some("--help") | Some("-h") | Some("help") => {
            print_help();
            Ok(true)
        }
        _ => Ok(false),
    }
}

fn print_help() {
    println!(
        "local-memory {ver} — offline semantic memory MCP server & CLI

USAGE:
  local-memory <global|project>                         Run MCP server over stdio
  local-memory serve [--listen HOST:PORT] [--token-file PATH]
                                                        Run shared loopback HTTP MCP daemon
  local-memory search [--scope project|global] [--mode hybrid|semantic|exact] [--tag TAG] [--limit N] [--cwd DIR] <QUERY>
  local-memory store  [--scope project|global] [--tags t1,t2] [--type TYPE] [--cwd DIR] <CONTENT>
  local-memory list   [--scope project|global] [--tag TAG] [--type TYPE] [--limit N] [--cwd DIR]
  local-memory status [--cwd DIR]
  local-memory hook   <claude|agy|text>                 Fast (<5ms) SessionStart context hook
  local-memory consolidate <DB_PATH>                    Rebuild association graph edges",
        ver = env!("CARGO_PKG_VERSION")
    );
}

async fn cmd_search(args: &[String]) -> anyhow::Result<()> {
    let mut scope = Scope::Project;
    let mut mode_str = "hybrid".to_string();
    let mut tags: Vec<String> = Vec::new();
    let mut limit: usize = 5;
    let mut cwd: Option<PathBuf> = None;
    let mut query_parts: Vec<String> = Vec::new();

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--scope" | "-s" => {
                i += 1;
                let v = args.get(i).ok_or_else(|| anyhow::anyhow!("--scope requires global|project"))?;
                scope = Scope::parse(v).ok_or_else(|| anyhow::anyhow!("invalid --scope {v:?}"))?;
            }
            "--mode" | "-m" => {
                i += 1;
                mode_str = args
                    .get(i)
                    .ok_or_else(|| anyhow::anyhow!("--mode requires hybrid|semantic|exact"))?
                    .clone();
            }
            "--tag" | "--tags" | "-t" => {
                i += 1;
                let v = args.get(i).ok_or_else(|| anyhow::anyhow!("--tags requires value"))?;
                tags.extend(split_tag_string(v));
            }
            "--limit" | "-n" => {
                i += 1;
                let v = args.get(i).ok_or_else(|| anyhow::anyhow!("--limit requires number"))?;
                limit = v.parse::<usize>()?.clamp(1, 100);
            }
            "--cwd" => {
                i += 1;
                let v = args.get(i).ok_or_else(|| anyhow::anyhow!("--cwd requires path"))?;
                cwd = Some(PathBuf::from(v));
            }
            other => query_parts.push(other.to_string()),
        }
        i += 1;
    }

    let query = query_parts.join(" ");
    if query.trim().is_empty() && tags.is_empty() {
        return Err(anyhow::anyhow!(
            "usage: local-memory search [--scope project|global] [--mode hybrid|semantic|exact] [--tags t1,t2] [--limit N] <QUERY>"
        ));
    }

    let cfg = config_for_cli(scope, cwd.as_deref())?;
    if !cfg.db_path.is_file() {
        println!("No memories found (database does not exist yet: {})", cfg.db_path.display());
        return Ok(());
    }

    register_vec_extension()?;
    let storage = Storage::open(&cfg)?;
    let mode = SearchMode::parse(&mode_str);
    let sq = SearchQuery {
        query: if query.is_empty() { None } else { Some(query.clone()) },
        mode,
        tags: normalize_tags(&tags),
        tag_match: TagMatch::Any,
        after: None,
        before: None,
        limit,
        include_superseded: false,
    };

    let hits = if query.is_empty() {
        storage.search_filtered(&sq)?
    } else if matches!(mode, SearchMode::Exact) {
        storage.search(&sq, None)?
    } else {
        let embed = EmbedClient::new(cfg.embed.clone())?;
        let vec = embed.embed_one(&query).await?;
        storage.search(&sq, Some(&vec))?
    };

    println!("{}", format::search_results(&query, &mode_str, &hits));
    Ok(())
}

async fn cmd_store(args: &[String]) -> anyhow::Result<()> {
    let mut scope = Scope::Project;
    let mut tags: Vec<String> = Vec::new();
    let mut mem_type = "note".to_string();
    let mut cwd: Option<PathBuf> = None;
    let mut content_parts: Vec<String> = Vec::new();

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--scope" | "-s" => {
                i += 1;
                let v = args.get(i).ok_or_else(|| anyhow::anyhow!("--scope requires global|project"))?;
                scope = Scope::parse(v).ok_or_else(|| anyhow::anyhow!("invalid --scope {v:?}"))?;
            }
            "--tag" | "--tags" | "-t" => {
                i += 1;
                let v = args.get(i).ok_or_else(|| anyhow::anyhow!("--tags requires value"))?;
                tags.extend(split_tag_string(v));
            }
            "--type" => {
                i += 1;
                mem_type = args
                    .get(i)
                    .ok_or_else(|| anyhow::anyhow!("--type requires value"))?
                    .clone();
            }
            "--cwd" => {
                i += 1;
                let v = args.get(i).ok_or_else(|| anyhow::anyhow!("--cwd requires path"))?;
                cwd = Some(PathBuf::from(v));
            }
            other => content_parts.push(other.to_string()),
        }
        i += 1;
    }

    let content = content_parts.join(" ");
    if content.trim().is_empty() {
        return Err(anyhow::anyhow!(
            "usage: local-memory store [--scope project|global] [--tags t1,t2] [--type decision|note|bug|preference] <CONTENT>"
        ));
    }

    let cfg = config_for_cli(scope, cwd.as_deref())?;
    register_vec_extension()?;
    let storage = Storage::open(&cfg)?;
    let embed = EmbedClient::new(cfg.embed.clone())?;
    let vec = embed.embed_one(&content).await?;

    let mut norm_tags = normalize_tags(&tags);
    if norm_tags.is_empty() {
        norm_tags.push("untagged".to_string());
    }
    let metadata = serde_json::json!({
        "embedding_model": cfg.embed.model,
        "embedding_dimension": storage.embedding_dim(),
    });
    let store_args = StoreArgs {
        content,
        tags: norm_tags,
        memory_type: Some(mem_type),
        metadata,
        conversation_id: None,
    };

    match storage.store(&store_args, &vec)? {
        StoreOutcome::Stored { content_hash } => println!("{}", format::store_ok(&content_hash)),
        StoreOutcome::Duplicate { content_hash } => {
            println!("{}", format::store_duplicate(&content_hash))
        }
        StoreOutcome::SemanticDuplicate { existing_hash } => {
            println!("{}", format::store_semantic_duplicate(&existing_hash))
        }
    }
    Ok(())
}

fn cmd_list(args: &[String]) -> anyhow::Result<()> {
    let mut scope = Scope::Project;
    let mut tags: Vec<String> = Vec::new();
    let mut memory_type: Option<String> = None;
    let mut limit: usize = 10;
    let mut cwd: Option<PathBuf> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--scope" | "-s" => {
                i += 1;
                let v = args.get(i).ok_or_else(|| anyhow::anyhow!("--scope requires global|project"))?;
                scope = Scope::parse(v).ok_or_else(|| anyhow::anyhow!("invalid --scope {v:?}"))?;
            }
            "--tag" | "--tags" | "-t" => {
                i += 1;
                let v = args.get(i).ok_or_else(|| anyhow::anyhow!("--tags requires value"))?;
                tags.extend(split_tag_string(v));
            }
            "--type" => {
                i += 1;
                memory_type = Some(
                    args.get(i)
                        .ok_or_else(|| anyhow::anyhow!("--type requires value"))?
                        .clone(),
                );
            }
            "--limit" | "-n" => {
                i += 1;
                let v = args.get(i).ok_or_else(|| anyhow::anyhow!("--limit requires number"))?;
                limit = v.parse::<usize>()?.clamp(1, 100);
            }
            "--cwd" => {
                i += 1;
                let v = args.get(i).ok_or_else(|| anyhow::anyhow!("--cwd requires path"))?;
                cwd = Some(PathBuf::from(v));
            }
            unknown => return Err(anyhow::anyhow!("unknown list option {unknown:?}")),
        }
        i += 1;
    }

    let cfg = config_for_cli(scope, cwd.as_deref())?;
    if !cfg.db_path.is_file() {
        println!("No memories stored yet ({})", cfg.db_path.display());
        return Ok(());
    }

    register_vec_extension()?;
    let storage = Storage::open(&cfg)?;
    let page = storage.list(&ListQuery {
        page: 1,
        page_size: limit,
        tags: normalize_tags(&tags),
        tag_match: TagMatch::Any,
        memory_type,
    })?;

    println!(
        "Showing {} of {} memories ({}):",
        page.memories.len(),
        page.total,
        cfg.db_path.display()
    );
    for (idx, m) in page.memories.iter().enumerate() {
        let short_hash = &m.content_hash[..m.content_hash.len().min(12)];
        let kind = m.memory_type.as_deref().unwrap_or("note");
        let tags_disp = if m.tags.is_empty() {
            String::new()
        } else {
            format!(" [{}]", m.tags.join(", "))
        };
        let one_line = m.content.split_whitespace().collect::<Vec<_>>().join(" ");
        println!("{}. ({} · {}){} {}", idx + 1, short_hash, kind, tags_disp, one_line);
    }
    Ok(())
}

async fn cmd_status(args: &[String]) -> anyhow::Result<()> {
    let mut cwd: Option<PathBuf> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--cwd" => {
                i += 1;
                let v = args.get(i).ok_or_else(|| anyhow::anyhow!("--cwd requires path"))?;
                cwd = Some(PathBuf::from(v));
            }
            unknown => return Err(anyhow::anyhow!("unknown status option {unknown:?}")),
        }
        i += 1;
    }

    let global_cfg = config_for_cli(Scope::Global, None)?;
    let project_cfg = config_for_cli(Scope::Project, cwd.as_deref())?;

    let describe_db = |p: &Path| -> String {
        if !p.is_file() {
            return format!("{} (not created yet)", p.display());
        }
        match Connection::open_with_flags(p, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY) {
            Ok(conn) => {
                let live: i64 = conn
                    .query_row(
                        "SELECT COUNT(*) FROM memories WHERE deleted_at IS NULL AND (superseded_by IS NULL OR superseded_by = '')",
                        [],
                        |r| r.get(0),
                    )
                    .unwrap_or(0);
                let edges: i64 = conn
                    .query_row("SELECT COUNT(*) FROM memory_graph", [], |r| r.get(0))
                    .unwrap_or(0);
                format!("{} (active memories: {live}, graph edges: {edges})", p.display())
            }
            Err(e) => format!("{} (open error: {e})", p.display()),
        }
    };

    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_millis(800))
        .build()?;
    let embed_up = client
        .get(format!("http://127.0.0.1:{}/health", global_cfg.embed.embed_port))
        .send()
        .await
        .is_ok_and(|r| r.status().is_success());
    let daemon_up = client
        .get(format!("http://{}/health", crate::daemon::DEFAULT_LISTEN))
        .send()
        .await
        .is_ok_and(|r| r.status().is_success());

    println!("local-memory {}", env!("CARGO_PKG_VERSION"));
    println!("  global DB : {}", describe_db(&global_cfg.db_path));
    println!("  project DB: {}", describe_db(&project_cfg.db_path));
    println!(
        "  embeddings: {} (port {}, idle unload {}s)",
        if embed_up { "warm" } else { "sleeping (lazy-starts on demand)" },
        global_cfg.embed.embed_port,
        global_cfg.embed.idle_sleep_secs
    );
    println!(
        "  HTTP daemon: {} (http://{})",
        if daemon_up { "running" } else { "stopped" },
        crate::daemon::DEFAULT_LISTEN
    );
    Ok(())
}

/// Read-only `<5ms` `SessionStart` hook emitter. Never creates `.db` files or
/// `.local-memory/` directories and never starts `llama-server`.
fn cmd_hook(args: &[String]) -> anyhow::Result<()> {
    let target = args.first().map(String::as_str).unwrap_or("text");

    // Non-blocking / bounded stdin read: Claude Code and Antigravity pipe a small
    // JSON object (`cwd`, `workspacePaths`) and close stdin.
    let mut stdin_buf = String::new();
    if !atty_stdin() {
        let _ = std::io::stdin().take(64 * 1024).read_to_string(&mut stdin_buf);
    }

    let hook_cwd = extract_hook_cwd(&stdin_buf)
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."));

    let summary = build_startup_context(&hook_cwd);

    match target {
        "agy" | "antigravity" => {
            // Strict protojson SessionStart output per Antigravity hooks.md:
            // empty `{}` when nothing to inject, else `{"injectSteps":[{"systemMessage":{"systemMessage":"..."}}]}`.
            if summary.is_empty() {
                println!("{{}}");
            } else {
                let payload = serde_json::json!({
                    "injectSteps": [
                        {
                            "systemMessage": {
                                "systemMessage": summary
                            }
                        }
                    ]
                });
                println!("{}", serde_json::to_string(&payload)?);
            }
        }
        "claude" | "text" => {
            if !summary.is_empty() {
                println!("{summary}");
            }
        }
        other => {
            return Err(anyhow::anyhow!(
                "unknown hook target {other:?}; expected claude, agy, or text"
            ));
        }
    }
    Ok(())
}

#[cfg(unix)]
fn atty_stdin() -> bool {
    // SAFETY: `isatty` takes a plain file descriptor integer and has no memory hazards.
    unsafe { libc::isatty(libc::STDIN_FILENO) == 1 }
}

#[cfg(not(unix))]
fn atty_stdin() -> bool {
    false
}

/// Extract `cwd` or `workspacePaths[0]` from a hook stdin JSON payload.
pub fn extract_hook_cwd(stdin_json: &str) -> Option<PathBuf> {
    let v: serde_json::Value = serde_json::from_str(stdin_json.trim()).ok()?;
    if let Some(ws) = v
        .get("workspacePaths")
        .and_then(|w| w.as_array())
        .and_then(|a| a.first())
        .and_then(|s| s.as_str())
        .filter(|s| !s.is_empty())
    {
        return Some(PathBuf::from(ws));
    }
    if let Some(cwd) = v
        .get("cwd")
        .and_then(|c| c.as_str())
        .filter(|s| !s.is_empty())
    {
        return Some(PathBuf::from(cwd));
    }
    None
}

/// Query up to 3 global preferences + 5 recent active project memories directly
/// from SQLite in read-only mode (never creates files, never calls llama-server).
pub fn build_startup_context(cwd: &Path) -> String {
    let global_rows = std::env::var_os("HOME")
        .map(PathBuf::from)
        .map(|h| Config::resolve_global_dir(&h).join("global.db"))
        .filter(|p| p.is_file())
        .map(|p| read_recent_memories(&p, 3))
        .unwrap_or_default();

    let project_root = Config::find_project_root(cwd);
    let project_db = Config::resolve_project_db_path(&project_root);
    // Avoid reading global.db twice if CWD happens to point at the global dir.
    let project_rows = if project_db.is_file() {
        read_recent_memories(&project_db, 5)
    } else {
        Vec::new()
    };

    if global_rows.is_empty() && project_rows.is_empty() {
        return String::new();
    }

    let mut out = String::from("[local-memory startup context — use `memory_search` for deeper recall, `memory_store` / `memory_update(versioned:true)` for new facts]\n");
    if !global_rows.is_empty() {
        out.push_str("Global preferences:\n");
        for line in global_rows {
            out.push_str("  - ");
            out.push_str(&line);
            out.push('\n');
        }
    }
    if !project_rows.is_empty() {
        out.push_str(&format!("Project memories ({}):\n", project_root.display()));
        for line in project_rows {
            out.push_str("  - ");
            out.push_str(&line);
            out.push('\n');
        }
    }
    out.trim_end().to_string()
}

fn read_recent_memories(db_path: &Path, limit: usize) -> Vec<String> {
    let Ok(conn) = Connection::open_with_flags(
        db_path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    ) else {
        return Vec::new();
    };
    let _ = conn.busy_timeout(std::time::Duration::from_millis(250));
    let Ok(mut stmt) = conn.prepare(
        "SELECT substr(content_hash, 1, 10), COALESCE(memory_type, 'note'), content \
         FROM memories \
         WHERE deleted_at IS NULL AND (superseded_by IS NULL OR superseded_by = '') \
         ORDER BY COALESCE(updated_at, created_at) DESC \
         LIMIT ?1",
    ) else {
        return Vec::new();
    };
    let Ok(rows) = stmt.query_map([limit as i64], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
        ))
    }) else {
        return Vec::new();
    };

    let mut items = Vec::new();
    for row in rows.flatten() {
        let (short_hash, kind, content) = row;
        let compact = content.split_whitespace().collect::<Vec<_>>().join(" ");
        let snippet = truncate_chars(&compact, 220);
        items.push(format!("[{short_hash} · {kind}] {snippet}"));
    }
    items
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    let mut chars = s.chars();
    let taken: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{taken}…")
    } else {
        taken
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_cwd_and_workspace_paths_from_hook_json() {
        assert_eq!(
            extract_hook_cwd(r#"{"workspacePaths":["/tmp/repo"],"cwd":"/tmp"}"#),
            Some(PathBuf::from("/tmp/repo"))
        );
        assert_eq!(
            extract_hook_cwd(r#"{"cwd":"/tmp/only-cwd"}"#),
            Some(PathBuf::from("/tmp/only-cwd"))
        );
        assert_eq!(extract_hook_cwd("not-json"), None);
    }

    #[test]
    fn startup_context_does_not_create_db_in_empty_dir() {
        let empty = std::env::temp_dir().join(format!("lm-hook-empty-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&empty);
        std::fs::create_dir_all(&empty).unwrap();
        let _ = build_startup_context(&empty);
        assert!(
            !empty.join(".local-memory").exists(),
            "hook must never create .local-memory in directories without one"
        );
        let _ = std::fs::remove_dir_all(&empty);
    }
}
