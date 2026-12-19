//! Runtime configuration, resolved from environment + argv scope.
//!
//! The binary is self-contained: given just a `global | project` argv token it
//! resolves the DB path (anchoring project memory to the repo root itself),
//! embedding settings, and the local llama.cpp server it lazily starts. Every
//! input has an env override (`MCP_MEMORY_SQLITE_PATH`, `MCP_EXTERNAL_EMBEDDING_*`,
//! `MEMORY_EMBED_*`) so a launch wrapper can still pin them, but none is required.

use std::path::PathBuf;

/// Server name advertised in the MCP `initialize` response. Clients are configured
/// against this exact name, so it must stay `"memory"`.
pub const SERVER_NAME: &str = "memory";

/// Default embedding width for a freshly-created DB's `vec0` table. Override with
/// `MCP_EXTERNAL_EMBEDDING_DIM` to use a different model; an existing DB keeps the
/// width it was created with (auto-detected on open).
pub const DEFAULT_EMBEDDING_DIM: usize = 2560;

/// Default llama.cpp model repo (the `-hf` arg) the binary starts when the
/// embedding server isn't already up. Override with `MEMORY_EMBED_REPO`.
/// Used as a fallback for resolving the local GGUF path when
/// `MEMORY_EMBED_MODEL_PATH` is not set.
pub const DEFAULT_EMBED_REPO: &str = "Qwen/Qwen3-Embedding-4B-GGUF:Q8_0";

/// Default local embedding-server port; matches the llama.cpp server the binary
/// starts. Override with `MEMORY_EMBED_PORT` (also parsed from the embedding URL).
pub const DEFAULT_EMBED_PORT: u16 = 11434;

/// Default idle seconds after which `llama-server` puts the loaded GGUF model
/// to sleep (unloading weights/KV buffers from RAM/VRAM until the next embed).
/// Set `MEMORY_EMBED_IDLE_SECS=0` (or `-1`) to keep the model permanently warm.
pub const DEFAULT_EMBED_IDLE_SECS: i64 = 300;

/// Upper bound sqlite-vec enforces on the `k` of a KNN query.
pub const MAX_KNN_K: usize = 4096;

/// Primary per-project memory directory name (`<root>/.local-memory/`).
pub const PROJECT_DIR_NAME: &str = ".local-memory";
/// Legacy per-project directory name (`<root>/.opencode-memory/`), honored automatically when present.
pub const LEGACY_PROJECT_DIR_NAME: &str = ".opencode-memory";
/// Primary global memory directory relative to `$HOME` (`~/.config/local-memory`).
pub const GLOBAL_REL_DIR: &str = ".config/local-memory";
/// Legacy global memory directory relative to `$HOME` (`~/.config/opencode/memory`).
pub const LEGACY_GLOBAL_REL_DIR: &str = ".config/opencode/memory";

/// Two-tier scope, selected by argv\[1\] (`global` or `project`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// Cross-project user-level store: `~/.config/local-memory/global.db`.
    Global,
    /// Per-project store anchored to the project root: `<root>/.local-memory/project.db`.
    Project,
}

impl Scope {
    /// Parse the argv scope token. Returns `None` for anything but `global`/`project`,
    /// which the caller treats as a usage error.
    pub fn parse(arg: &str) -> Option<Self> {
        match arg {
            "global" => Some(Scope::Global),
            "project" => Some(Scope::Project),
            _ => None,
        }
    }
}

/// Embedding-client configuration. Defaults target the local llama.cpp server on
/// port 11434.
#[derive(Debug, Clone)]
pub struct EmbedConfig {
    /// `MCP_EXTERNAL_EMBEDDING_URL`, default `http://127.0.0.1:11434/v1/embeddings`.
    pub url: String,
    /// `MCP_EXTERNAL_EMBEDDING_MODEL`, default `qwen3-embedding-4b`. The value is
    /// cosmetic — llama.cpp serves whichever GGUF it was loaded with.
    pub model: String,
    /// `MCP_EXTERNAL_EMBEDDING_API_KEY`, optional Bearer token.
    pub api_key: Option<String>,
    /// Optional power-user override: a script run as `<script> ensure` to bring the
    /// embedding server up (it owns its own readiness wait). Resolved from
    /// `MEMORY_EMBED_ENSURE` or a bundled `llama-embed.sh` next to the binary. When
    /// unset, the binary starts `llama-server` itself (see `llama_server`).
    pub ensure_script: Option<PathBuf>,
    /// Path to the `llama-server` binary used for the built-in lazy start when no
    /// `ensure_script` is set. Resolved from `LLAMA_SERVER`, then `PATH`, then the
    /// Homebrew default. `None` means we can't self-start — we just wait for an
    /// externally-managed server to answer.
    pub llama_server: Option<PathBuf>,
    /// llama.cpp model repo (`-hf` fallback) for the built-in start. `MEMORY_EMBED_REPO`,
    /// default [`DEFAULT_EMBED_REPO`]. Also used to resolve the local GGUF path
    /// from the HF cache when no explicit `MEMORY_EMBED_MODEL_PATH` is set.
    pub embed_repo: String,
    /// Port the local embedding server listens on (built-in start + `/health`
    /// polling). `MEMORY_EMBED_PORT`, else parsed from `url`, else [`DEFAULT_EMBED_PORT`].
    pub embed_port: u16,
    /// Idle seconds before `llama-server` enters sleeping state and unloads the
    /// model (`--sleep-idle-seconds`). `MEMORY_EMBED_IDLE_SECS`, default 300s;
    /// `<= 0` disables idle sleep.
    pub idle_sleep_secs: i64,
    /// How long to poll `/health` after a built-in start before giving up and
    /// retrying the request anyway. `MEMORY_EMBED_READY_TIMEOUT`, default 40s.
    pub ready_timeout_secs: u64,
    /// Per-request timeout; kept >= ~40s so the first call can absorb a cold model load.
    pub timeout_secs: u64,
    /// Number of inputs sent per embedding request.
    pub batch_size: usize,
    /// Expected embedding width; returned vectors that don't match are rejected.
    /// Defaults to [`DEFAULT_EMBEDDING_DIM`], overridable via `MCP_EXTERNAL_EMBEDDING_DIM`.
    pub embedding_dim: usize,
}

/// Fully resolved configuration for one server process.
#[derive(Debug, Clone)]
pub struct Config {
    /// Scope of this server process (`Global` or `Project`).
    pub scope: Scope,
    /// Absolute path to the sqlite-vec DB for this scope (`MCP_MEMORY_SQLITE_PATH`).
    pub db_path: PathBuf,
    pub embed: EmbedConfig,
}

impl Config {
    /// Resolve full config from the scope arg + environment.
    ///
    /// An explicit absolute `MCP_MEMORY_SQLITE_PATH` always wins (used verbatim, no
    /// anchoring); otherwise the path is derived from scope:
    ///   * Global  -> `~/.config/local-memory/global.db` (falls back to `~/.config/opencode/memory/global.db` if present)
    ///   * Project -> project-root walk (git toplevel, then marker walk, then CWD)
    ///                + `/.local-memory/project.db` (falls back to `/.opencode-memory/project.db` if present).
    pub fn from_env(scope: Scope) -> crate::error::Result<Self> {
        let home = std::env::var_os("HOME").map(PathBuf::from);

        // DB path resolution:
        //   * An explicit ABSOLUTE MCP_MEMORY_SQLITE_PATH always wins (no anchoring).
        //   * Otherwise: Global -> ~/.config/local-memory/global.db (with legacy fallback);
        //               Project -> <project-root>/.local-memory/project.db (with legacy fallback).
        let env_path = std::env::var_os("MCP_MEMORY_SQLITE_PATH").map(PathBuf::from);
        let db_path = match env_path {
            Some(p) if p.is_absolute() => p,
            _ => match scope {
                Scope::Global => {
                    let base = home
                        .clone()
                        .ok_or_else(|| crate::error::MemoryError::Other("HOME not set".into()))?;
                    Config::resolve_global_dir(&base).join("global.db")
                }
                Scope::Project => {
                    let cwd = std::env::current_dir()
                        .map_err(|e| crate::error::MemoryError::Other(format!("cwd: {e}")))?;
                    let root = Config::find_project_root(&cwd);
                    Config::resolve_project_db_path(&root)
                }
            },
        };

        // Embedding config — defaults to the local llama.cpp server on port 11434.
        let url = std::env::var("MCP_EXTERNAL_EMBEDDING_URL")
            .unwrap_or_else(|_| "http://127.0.0.1:11434/v1/embeddings".to_string());
        let model = std::env::var("MCP_EXTERNAL_EMBEDDING_MODEL")
            .unwrap_or_else(|_| "qwen3-embedding-4b".to_string());
        let api_key = std::env::var("MCP_EXTERNAL_EMBEDDING_API_KEY").ok().filter(|s| !s.is_empty());

        // Resolve llama-embed.sh for lazy-ensure self-heal: explicit override
        // (MEMORY_EMBED_ENSURE), else next to the running binary, else at the repo
        // root (binary lives at <repo>/rust-memory/target/release/local-memory).
        let ensure_script = std::env::var_os("MEMORY_EMBED_ENSURE")
            .map(PathBuf::from)
            .or_else(|| {
                std::env::current_exe().ok().and_then(|exe| {
                    exe.parent().map(|d| d.join("llama-embed.sh"))
                })
            })
            .or_else(|| {
                std::env::current_exe()
                    .ok()
                    .and_then(|exe| exe.ancestors().nth(4).map(|root| root.join("llama-embed.sh")))
            })
            .filter(|p| p.exists());

        let timeout_secs = std::env::var("MCP_EXTERNAL_EMBEDDING_TIMEOUT")
            .ok()
            .and_then(|s| s.parse::<u64>().ok())
            // `> 0` like the siblings: a 0 timeout instant-fails every request.
            .filter(|t| *t > 0)
            .unwrap_or(60);
        let embedding_dim = std::env::var("MCP_EXTERNAL_EMBEDDING_DIM")
            .ok()
            .and_then(|s| s.parse::<usize>().ok())
            .filter(|d| *d > 0)
            .unwrap_or(DEFAULT_EMBEDDING_DIM);

        // Built-in lazy-start settings (used only when `ensure_script` is unset).
        let embed_repo =
            std::env::var("MEMORY_EMBED_REPO").unwrap_or_else(|_| DEFAULT_EMBED_REPO.to_string());
        let embed_port = std::env::var("MEMORY_EMBED_PORT")
            .ok()
            .and_then(|s| s.parse::<u16>().ok())
            .filter(|p| *p > 0)
            .or_else(|| parse_port_from_url(&url))
            .unwrap_or(DEFAULT_EMBED_PORT);
        let idle_sleep_secs = std::env::var("MEMORY_EMBED_IDLE_SECS")
            .ok()
            .and_then(|s| s.parse::<i64>().ok())
            .unwrap_or(DEFAULT_EMBED_IDLE_SECS);
        let ready_timeout_secs = std::env::var("MEMORY_EMBED_READY_TIMEOUT")
            .ok()
            .and_then(|s| s.parse::<u64>().ok())
            .filter(|t| *t > 0)
            .unwrap_or(40);
        let llama_server = find_llama_server();

        Ok(Config {
            scope,
            db_path,
            embed: EmbedConfig {
                url,
                model,
                api_key,
                ensure_script,
                llama_server,
                embed_repo,
                embed_port,
                idle_sleep_secs,
                ready_timeout_secs,
                timeout_secs,
                batch_size: 32,
                embedding_dim,
            },
        })
    }

    /// Resolve the global memory directory under `home`, preferring
    /// `~/.config/local-memory` and falling back to `~/.config/opencode/memory`
    /// when an unmigrated legacy directory exists.
    pub fn resolve_global_dir(home: &std::path::Path) -> PathBuf {
        let primary = home.join(GLOBAL_REL_DIR);
        if primary.exists() {
            return primary;
        }
        let legacy = home.join(LEGACY_GLOBAL_REL_DIR);
        if legacy.exists() {
            return legacy;
        }
        primary
    }

    /// Resolve the project DB path inside `project_root`, preferring
    /// `.local-memory/project.db` and falling back to `.opencode-memory/project.db`
    /// so existing repositories keep their memories with zero manual migration.
    pub fn resolve_project_db_path(project_root: &std::path::Path) -> PathBuf {
        let primary = project_root.join(PROJECT_DIR_NAME).join("project.db");
        if primary.exists() {
            return primary;
        }
        let legacy = project_root.join(LEGACY_PROJECT_DIR_NAME).join("project.db");
        if legacy.exists() {
            return legacy;
        }
        primary
    }

    /// Walk from `cwd` to the project root: git toplevel if available, else the
    /// nearest ancestor holding a project marker, else `cwd` itself.
    pub fn find_project_root(cwd: &std::path::Path) -> PathBuf {
        // 1. git toplevel
        if let Ok(out) = std::process::Command::new("git")
            .arg("-C")
            .arg(cwd)
            .args(["rev-parse", "--show-toplevel"])
            .output()
        {
            if out.status.success() {
                let top = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if !top.is_empty() {
                    return PathBuf::from(top);
                }
            }
        }

        // 2. nearest ancestor (up to $HOME) holding a project marker.
        let home = std::env::var_os("HOME").map(PathBuf::from);
        const DIR_MARKERS: &[&str] = &[
            PROJECT_DIR_NAME,
            LEGACY_PROJECT_DIR_NAME,
            ".git",
            ".hg",
            ".svn",
        ];
        const FILE_MARKERS: &[&str] = &[
            "pyproject.toml", "setup.py", "package.json", "Cargo.toml", "go.mod",
            "pom.xml", "CMakeLists.txt", "CLAUDE.md", "AGENTS.md",
        ];
        let mut d: &std::path::Path = cwd;
        loop {
            if Some(d) == home.as_deref() || d.parent().is_none() {
                break;
            }
            let has_marker = DIR_MARKERS.iter().any(|m| d.join(m).is_dir())
                || FILE_MARKERS.iter().any(|m| d.join(m).is_file());
            if has_marker {
                return d.to_path_buf();
            }
            match d.parent() {
                Some(p) => d = p,
                None => break,
            }
        }

        // 3. CWD as last resort.
        cwd.to_path_buf()
    }
}

/// Resolve the GGUF model file path for the built-in start (`-m`).
///
/// Precedence:
///   1. `MEMORY_EMBED_MODEL_PATH` env var (must point to an existing .gguf).
///   2. HF cache: `$HF_HOME/hub/models--<repo-slashes-to-dashes>/snapshots/<refs/main>/*.gguf`,
///      preferring a filename containing the `:selector` portion of `embed_repo`.
///
/// Returns `None` when neither resolves — the caller then falls back to `-hf`
/// (network download), which is the fragile path we're moving away from.
///
/// Called lazily from `spawn_llama_server` (not at config-build time) so a
/// `prefetch` done after the binary started is picked up on the next spawn.
pub(crate) fn resolve_model_path(embed_repo: &str) -> Option<PathBuf> {
    // 1. Explicit override.
    if let Some(p) = std::env::var_os("MEMORY_EMBED_MODEL_PATH") {
        let path = PathBuf::from(p);
        if path.is_file() {
            return Some(path);
        }
    }
    // 2. Resolve from the HF cache.
    //    Check HF_HOME first (explicit override), then fall back to
    //    $HOME/.cache/huggingface. Checking HF_HOME first avoids an
    //    early-return when HF_HOME is set but HOME is unset.
    let cache_root = std::env::var_os("HF_HOME")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .map(|h| PathBuf::from(h).join(".cache/huggingface"))
        })?;
    let (repo, selector) = embed_repo.split_once(':').unwrap_or((embed_repo, ""));
    let cache_dir = cache_root
        .join("hub")
        .join(format!("models--{}", repo.replace('/', "--")));
    let snapshot = std::fs::read_to_string(cache_dir.join("refs/main"))
        .ok()?
        .trim()
        .to_string();
    let snap_dir = cache_dir.join("snapshots").join(&snapshot);
    // Find a .gguf, preferring one whose name contains the selector (e.g. "Q8_0").
    // Sort entries by filename for deterministic tie-breaking (matches the
    // shell script's `ls` which sorts alphabetically).
    let mut entries: Vec<_> = std::fs::read_dir(&snap_dir).ok()?.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    let mut fallback: Option<PathBuf> = None;
    for entry in &entries {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) == Some("gguf") && path.is_file() {
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if !selector.is_empty() && name.contains(selector) {
                return Some(path);
            }
            if fallback.is_none() {
                fallback = Some(path);
            }
        }
    }
    fallback
}

/// Locate the `llama-server` binary for the built-in embedding start: explicit
/// `LLAMA_SERVER`, then the first hit on `PATH`, then the Homebrew default. `None`
/// when nothing is found (the binary then only waits for an external server).
fn find_llama_server() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("LLAMA_SERVER") {
        let p = PathBuf::from(p);
        if p.is_file() {
            return Some(p);
        }
    }
    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            let cand = dir.join("llama-server");
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    let brew = PathBuf::from("/opt/homebrew/bin/llama-server");
    brew.is_file().then_some(brew)
}

/// Pull the port out of an `http://host:port/path` URL, used to keep the built-in
/// start's `--port` and `/health` probe aligned with `MCP_EXTERNAL_EMBEDDING_URL`.
/// `None` if the authority has no explicit port.
fn parse_port_from_url(url: &str) -> Option<u16> {
    let authority = url.split("://").nth(1)?.split('/').next()?;
    authority.rsplit(':').next()?.parse::<u16>().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scope_parse_global() {
        assert_eq!(Scope::parse("global"), Some(Scope::Global));
    }

    #[test]
    fn scope_parse_project() {
        assert_eq!(Scope::parse("project"), Some(Scope::Project));
    }

    #[test]
    fn scope_parse_invalid() {
        assert_eq!(Scope::parse("anything_else"), None);
        assert_eq!(Scope::parse(""), None);
    }

    #[test]
    fn project_root_finds_via_git() {
        // This test runs inside this crate's git repo, so find_project_root
        // should resolve the root via the git toplevel.
        let root = Config::find_project_root(
            &std::env::current_dir().expect("cwd"),
        );
        assert!(root.join(".git").is_dir(), "expected root with .git; got {root:?}");
    }

    #[test]
    fn project_root_finds_via_parent_cargo_toml() {
        // CWD is the crate root (rust-memory/) which has Cargo.toml.
        // But git toplevel wins, returning the workspace root.
        let cwd = std::env::current_dir().expect("cwd");
        assert!(cwd.join("Cargo.toml").is_file(), "test must run in crate root");
        let root = Config::find_project_root(&cwd);
        // Workspace root has .git; Cargo.toml lives in rust-memory/ not at root.
        assert!(root.join(".git").is_dir(), "expected git-toplevel as root; got {root:?}");
    }

    #[test]
    fn port_parsed_from_url() {
        assert_eq!(parse_port_from_url("http://127.0.0.1:11434/v1/embeddings"), Some(11434));
        assert_eq!(parse_port_from_url("https://embed.local:8080/v1/embeddings"), Some(8080));
        // No explicit port -> None (caller falls back to the default).
        assert_eq!(parse_port_from_url("http://embed.local/v1/embeddings"), None);
    }

    #[test]
    fn project_db_path_honors_legacy_fallback() {
        let dir = std::env::temp_dir().join(format!("lm-fallback-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        // Fresh project defaults to `.local-memory/project.db`.
        assert_eq!(
            Config::resolve_project_db_path(&dir),
            dir.join(".local-memory/project.db")
        );

        // Existing `.opencode-memory/project.db` is used automatically when `.local-memory` is absent.
        let legacy_db = dir.join(".opencode-memory/project.db");
        std::fs::create_dir_all(legacy_db.parent().unwrap()).unwrap();
        std::fs::write(&legacy_db, b"").unwrap();
        assert_eq!(Config::resolve_project_db_path(&dir), legacy_db);

        // Once `.local-memory/project.db` exists, primary wins.
        let primary_db = dir.join(".local-memory/project.db");
        std::fs::create_dir_all(primary_db.parent().unwrap()).unwrap();
        std::fs::write(&primary_db, b"").unwrap();
        assert_eq!(Config::resolve_project_db_path(&dir), primary_db);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
