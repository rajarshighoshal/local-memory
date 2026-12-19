//! Authenticated loopback Streamable HTTP transport for shared memory service.
//!
//! The existing stdio entry points remain the compatibility path. This module
//! adds one long-lived process with separate global and project MCP endpoints.
//! Project scope is selected from the connected client's `roots/list` response;
//! missing, ambiguous, non-file, or invalid roots fail closed.

use std::collections::HashMap;
use std::io::Read;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use axum::extract::{Request, State};
use axum::http::{header, HeaderValue, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use rmcp::model::{
    CallToolRequestParams, CallToolResult, ListToolsResult, PaginatedRequestParams, Root,
    ServerInfo, Tool,
};
use rmcp::service::{NotificationContext, RequestContext};
use rmcp::transport::streamable_http_server::{
    session::local::LocalSessionManager, StreamableHttpServerConfig, StreamableHttpService,
};
use rmcp::{ErrorData as McpError, RoleServer, ServerHandler};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use tokio::sync::RwLock;
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::config::{Config, Scope};
use crate::embed::EmbedClient;
use crate::maintenance;
use crate::storage::{register_vec_extension, Storage};
use crate::tools::MemoryServer;

pub const DEFAULT_LISTEN: &str = "127.0.0.1:11435";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServeOptions {
    pub listen: SocketAddr,
    pub token_file: PathBuf,
}

impl ServeOptions {
    pub fn parse(args: &[String]) -> anyhow::Result<Self> {
        let mut listen = DEFAULT_LISTEN.parse::<SocketAddr>()?;
        let mut token_file = default_token_file()?;
        let mut index = 0;
        while index < args.len() {
            match args[index].as_str() {
                "--listen" => {
                    index += 1;
                    let value = args
                        .get(index)
                        .ok_or_else(|| anyhow::anyhow!("--listen requires HOST:PORT"))?;
                    listen = value
                        .parse::<SocketAddr>()
                        .map_err(|e| anyhow::anyhow!("invalid --listen {value:?}: {e}"))?;
                }
                "--token-file" => {
                    index += 1;
                    let value = args
                        .get(index)
                        .ok_or_else(|| anyhow::anyhow!("--token-file requires a path"))?;
                    token_file = expand_home(value)?;
                }
                unknown => return Err(anyhow::anyhow!("unknown serve option {unknown:?}")),
            }
            index += 1;
        }
        if !listen.ip().is_loopback() {
            return Err(anyhow::anyhow!(
                "refusing non-loopback listen address {listen}; the memory daemon is local-only"
            ));
        }
        Ok(Self { listen, token_file })
    }
}

fn default_token_file() -> anyhow::Result<PathBuf> {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| anyhow::anyhow!("HOME not set"))?;
    let primary = home.join(".config/local-memory/daemon.token");
    if primary.exists() {
        return Ok(primary);
    }
    let legacy = home.join(".config/opencode/memory/daemon.token");
    if legacy.exists() {
        return Ok(legacy);
    }
    Ok(primary)
}

fn expand_home(value: &str) -> anyhow::Result<PathBuf> {
    if value == "~" {
        return std::env::var_os("HOME")
            .map(PathBuf::from)
            .ok_or_else(|| anyhow::anyhow!("HOME not set"));
    }
    if let Some(rest) = value.strip_prefix("~/") {
        return Ok(default_home()?.join(rest));
    }
    Ok(PathBuf::from(value))
}

fn default_home() -> anyhow::Result<PathBuf> {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| anyhow::anyhow!("HOME not set"))
}

#[derive(Clone)]
struct AuthToken {
    digest: [u8; 32],
}

impl AuthToken {
    fn read(path: &Path) -> anyhow::Result<Self> {
        let symlink_meta = std::fs::symlink_metadata(path)
            .map_err(|e| anyhow::anyhow!("read token metadata {}: {e}", path.display()))?;
        if symlink_meta.file_type().is_symlink() {
            return Err(anyhow::anyhow!(
                "refusing symlink token file {}; use a private regular file",
                path.display()
            ));
        }
        let mut options = std::fs::OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NOFOLLOW);
        }
        let mut file = options
            .open(path)
            .map_err(|e| anyhow::anyhow!("open token {}: {e}", path.display()))?;
        let metadata = file
            .metadata()
            .map_err(|e| anyhow::anyhow!("read token metadata {}: {e}", path.display()))?;
        if !metadata.file_type().is_file() {
            return Err(anyhow::anyhow!(
                "token path {} is not a regular file",
                path.display()
            ));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = metadata.permissions().mode() & 0o777;
            if mode & 0o077 != 0 {
                return Err(anyhow::anyhow!(
                    "token file {} must not be accessible by group/others (mode is {mode:o})",
                    path.display()
                ));
            }
        }
        let mut raw = String::new();
        file.read_to_string(&mut raw)
            .map_err(|e| anyhow::anyhow!("read token {}: {e}", path.display()))?;
        let token = raw.trim();
        if token.len() < 32 || token.len() > 4096 {
            return Err(anyhow::anyhow!(
                "token file {} must contain 32..4096 non-whitespace bytes",
                path.display()
            ));
        }
        Ok(Self {
            digest: Sha256::digest(token.as_bytes()).into(),
        })
    }

    fn accepts(&self, authorization: Option<&HeaderValue>) -> bool {
        let Some(value) = authorization.and_then(|value| value.to_str().ok()) else {
            return false;
        };
        let Some(token) = value.strip_prefix("Bearer ") else {
            return false;
        };
        let presented: [u8; 32] = Sha256::digest(token.as_bytes()).into();
        bool::from(self.digest.ct_eq(&presented))
    }
}

async fn require_bearer(
    State(token): State<Arc<AuthToken>>,
    request: Request,
    next: Next,
) -> Response {
    if token.accepts(request.headers().get(header::AUTHORIZATION)) {
        return next.run(request).await;
    }
    let mut response = (StatusCode::UNAUTHORIZED, "Unauthorized").into_response();
    response
        .headers_mut()
        .insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
    response
}

fn open_memory_server(cfg: Config, embed: Arc<EmbedClient>) -> anyhow::Result<MemoryServer> {
    let storage = Arc::new(Storage::open(&cfg)?);
    tracing::info!(vec = %storage.vec_version()?, db = %cfg.db_path.display(), "sqlite-vec ready");
    if let Some(found) = storage.embedding_model_mismatch(&cfg.embed.model) {
        tracing::warn!(
            configured = %cfg.embed.model,
            found = %found,
            db = %cfg.db_path.display(),
            "stored memories use a different embedding model"
        );
    }
    maintenance::spawn(cfg.db_path.clone());
    Ok(MemoryServer::new(storage, embed, Arc::new(cfg)))
}

struct ProjectServers {
    servers: Mutex<HashMap<PathBuf, Arc<MemoryServer>>>,
    embed: Arc<EmbedClient>,
    template: Config,
}

impl ProjectServers {
    fn new(embed: Arc<EmbedClient>, template: Config) -> Self {
        Self {
            servers: Mutex::new(HashMap::new()),
            embed,
            template,
        }
    }

    fn server_for(&self, root: &Path) -> Result<Arc<MemoryServer>, McpError> {
        // Anchor subdirectory roots to the enclosing git/project root so HTTP
        // `/mcp/project` resolves the exact same `.local-memory/project.db` (or
        // legacy `.opencode-memory/project.db`) as `local-memory project` over stdio.
        let anchored = Config::find_project_root(root);
        let mut servers = self
            .servers
            .lock()
            .map_err(|_| McpError::internal_error("project memory cache lock poisoned", None))?;
        if let Some(server) = servers.get(&anchored) {
            return Ok(Arc::clone(server));
        }
        let mut cfg = self.template.clone();
        cfg.scope = Scope::Project;
        cfg.db_path = Config::resolve_project_db_path(&anchored);
        let server = Arc::new(
            open_memory_server(cfg, Arc::clone(&self.embed)).map_err(|e| {
                McpError::internal_error(
                    format!("open project memory for {}: {e}", anchored.display()),
                    None,
                )
            })?,
        );
        servers.insert(anchored, Arc::clone(&server));
        Ok(server)
    }

    fn opened_db_paths(&self) -> Vec<PathBuf> {
        self.servers
            .lock()
            .map(|m| {
                m.keys()
                    .map(|root| Config::resolve_project_db_path(root))
                    .collect()
            })
            .unwrap_or_default()
    }
}

struct ProjectMemoryServer {
    projects: Arc<ProjectServers>,
    selected_root: RwLock<Option<PathBuf>>,
}

impl ProjectMemoryServer {
    fn new(projects: Arc<ProjectServers>) -> Self {
        Self {
            projects,
            selected_root: RwLock::new(None),
        }
    }

    async fn selected_server(
        &self,
        context: &RequestContext<RoleServer>,
    ) -> Result<Arc<MemoryServer>, McpError> {
        if let Some(parts) = context.extensions.get::<axum::http::request::Parts>() {
            if let Some(explicit_root) = project_root_from_http_parts(parts)? {
                *self.selected_root.write().await = Some(explicit_root.clone());
                return self.projects.server_for(&explicit_root);
            }
        }
        {
            let selected_root = self.selected_root.read().await;
            if let Some(root) = selected_root.as_ref() {
                return self.projects.server_for(root);
            }
        }
        let mut selected_root = self.selected_root.write().await;
        if let Some(root) = selected_root.as_ref() {
            return self.projects.server_for(root);
        }
        if let Some(info) = context.peer.peer_info() {
            if info.capabilities.roots.is_none() {
                return Err(McpError::invalid_params(
                    "project memory over HTTP requires either `?root=/abs/path`, an `X-Project-Root` header, or an MCP client advertising `roots` capability (or use `local-memory project` over stdio)",
                    None,
                ));
            }
        }
        let roots = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            context.peer.list_roots(),
        )
        .await
        .map_err(|_| {
            McpError::invalid_params(
                "timed out after 5s waiting for client MCP `roots/list` response; ensure client answers server requests over Streamable HTTP or use `local-memory project` over stdio",
                None,
            )
        })?
        .map_err(|e| {
            McpError::invalid_params(
                format!("project memory requires one client MCP root: {e}"),
                None,
            )
        })?;
        let root = project_root_from_roots(&roots.roots)?;
        *selected_root = Some(root.clone());
        drop(selected_root);
        self.projects.server_for(&root)
    }
}

fn validate_local_dir(path: &Path, label: &str) -> Result<PathBuf, McpError> {
    let canonical = std::fs::canonicalize(path).map_err(|e| {
        McpError::invalid_params(
            format!("canonicalize {label} {}: {e}", path.display()),
            None,
        )
    })?;
    if !canonical.is_dir() {
        return Err(McpError::invalid_params(
            format!("{label} {} is not a directory", canonical.display()),
            None,
        ));
    }
    Ok(canonical)
}

fn project_root_from_http_parts(
    parts: &axum::http::request::Parts,
) -> Result<Option<PathBuf>, McpError> {
    if let Some(header_val) = parts.headers.get("x-project-root") {
        let raw = header_val
            .to_str()
            .map_err(|_| McpError::invalid_params("X-Project-Root header must be UTF-8", None))?
            .trim();
        if raw.is_empty() {
            return Err(McpError::invalid_params(
                "X-Project-Root header must not be empty",
                None,
            ));
        }
        let expanded = expand_home(raw)
            .map_err(|e| McpError::invalid_params(format!("X-Project-Root: {e}"), None))?;
        return validate_local_dir(&expanded, "X-Project-Root").map(Some);
    }

    if let Some(query) = parts.uri.query() {
        let roots: Vec<String> = url::form_urlencoded::parse(query.as_bytes())
            .filter(|(k, _)| k == "root")
            .map(|(_, v)| v.into_owned())
            .collect();
        if roots.len() > 1 {
            return Err(McpError::invalid_params(
                "ambiguous multiple `root` query parameters on /mcp/project",
                None,
            ));
        }
        if let Some(raw) = roots.first() {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return Err(McpError::invalid_params(
                    "`root` query parameter must not be empty",
                    None,
                ));
            }
            let expanded = expand_home(trimmed)
                .map_err(|e| McpError::invalid_params(format!("query `root`: {e}"), None))?;
            return validate_local_dir(&expanded, "query `root`").map(Some);
        }
    }

    Ok(None)
}

fn project_root_from_roots(roots: &[Root]) -> Result<PathBuf, McpError> {
    if roots.len() != 1 {
        return Err(McpError::invalid_params(
            format!(
                "project memory requires exactly one MCP root; client returned {}",
                roots.len()
            ),
            None,
        ));
    }
    let url = Url::parse(&roots[0].uri)
        .map_err(|e| McpError::invalid_params(format!("invalid MCP root URI: {e}"), None))?;
    if url.scheme() != "file" {
        return Err(McpError::invalid_params(
            format!("project memory root must use file://, got {}", url.scheme()),
            None,
        ));
    }
    let path = url
        .to_file_path()
        .map_err(|_| McpError::invalid_params("MCP root is not a local file path", None))?;
    validate_local_dir(&path, "MCP root")
}

impl ServerHandler for ProjectMemoryServer {
    fn get_info(&self) -> ServerInfo {
        MemoryServer::server_info_for(Scope::Project)
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, McpError> {
        let server = self.selected_server(&context).await?;
        ServerHandler::call_tool(server.as_ref(), request, context).await
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, McpError> {
        Ok(ListToolsResult {
            tools: MemoryServer::tool_definitions(),
            ..Default::default()
        })
    }

    fn get_tool(&self, name: &str) -> Option<Tool> {
        MemoryServer::tool_definitions()
            .into_iter()
            .find(|tool| tool.name == name)
    }

    async fn on_roots_list_changed(&self, _context: NotificationContext<RoleServer>) {
        *self.selected_root.write().await = None;
    }
}

fn http_config(cancellation: &CancellationToken) -> StreamableHttpServerConfig {
    let mut config = StreamableHttpServerConfig::default();
    config.cancellation_token = cancellation.child_token();
    config
}

pub async fn serve(options: ServeOptions) -> anyhow::Result<()> {
    let token = Arc::new(AuthToken::read(&options.token_file)?);
    register_vec_extension()?;

    let global_cfg = Config::from_env(Scope::Global)?;
    let global_db_path = global_cfg.db_path.clone();
    let mut project_template = global_cfg.clone();
    project_template.scope = Scope::Project;
    let embed = Arc::new(EmbedClient::new(global_cfg.embed.clone())?);
    let global_server = open_memory_server(global_cfg, Arc::clone(&embed))?;
    let projects = Arc::new(ProjectServers::new(embed, project_template));

    let cancellation = CancellationToken::new();

    // Long-lived daemon periodic maintenance: check weekly stamps every 6 hours so
    // backups, quick_check/optimize, graph consolidation, and opt-in eviction keep
    // running on a 24/7 daemon without requiring restarts.
    {
        let cancel = cancellation.child_token();
        let projects_for_maint = Arc::clone(&projects);
        tokio::spawn(async move {
            let period = std::time::Duration::from_secs(6 * 3600);
            loop {
                tokio::select! {
                    _ = cancel.cancelled() => break,
                    _ = tokio::time::sleep(period) => {
                        maintenance::spawn(global_db_path.clone());
                        for db_path in projects_for_maint.opened_db_paths() {
                            maintenance::spawn(db_path);
                        }
                    }
                }
            }
        });
    }
    let global_service: StreamableHttpService<MemoryServer, LocalSessionManager> =
        StreamableHttpService::new(
            move || Ok(global_server.clone()),
            Default::default(),
            http_config(&cancellation),
        );
    let project_service: StreamableHttpService<ProjectMemoryServer, LocalSessionManager> = {
        let projects = Arc::clone(&projects);
        StreamableHttpService::new(
            move || Ok(ProjectMemoryServer::new(Arc::clone(&projects))),
            Default::default(),
            http_config(&cancellation),
        )
    };

    let protected = Router::new()
        .nest_service("/mcp/global", global_service)
        .nest_service("/mcp/project", project_service)
        .layer(middleware::from_fn_with_state(
            Arc::clone(&token),
            require_bearer,
        ));
    let app = Router::new()
        .route(
            "/health",
            get(|| async {
                Json(serde_json::json!({
                    "status": "healthy",
                    "service": "local-memory",
                    "version": env!("CARGO_PKG_VERSION"),
                    "endpoints": ["/mcp/global", "/mcp/project"],
                }))
            }),
        )
        .merge(protected);

    let listener = tokio::net::TcpListener::bind(options.listen).await?;
    tracing::info!(
        listen = %listener.local_addr()?,
        token_file = %options.token_file.display(),
        "starting shared memory daemon"
    );
    let shutdown = {
        let cancellation = cancellation.clone();
        async move {
            if let Err(error) = tokio::signal::ctrl_c().await {
                tracing::warn!(%error, "failed to install ctrl-c handler");
            }
            cancellation.cancel();
        }
    };
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown)
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root(uri: &str) -> Root {
        Root::new(uri)
    }

    #[test]
    fn options_reject_non_loopback() {
        let args = vec!["--listen".to_string(), "0.0.0.0:11435".to_string()];
        assert!(ServeOptions::parse(&args).is_err());
    }

    #[test]
    fn roots_must_be_exactly_one_local_directory() {
        assert!(project_root_from_roots(&[]).is_err());
        assert!(project_root_from_roots(&[root("https://example.com/repo")]).is_err());
        assert!(project_root_from_roots(&[root("file:///"), root("file:///tmp")]).is_err());
        let expected = std::fs::canonicalize(std::env::temp_dir()).expect("temp dir");
        let uri = Url::from_directory_path(&expected).expect("file URI");
        assert_eq!(
            project_root_from_roots(&[root(uri.as_str())]).unwrap(),
            expected
        );
    }

    #[test]
    fn http_parts_resolve_header_and_query_roots() {
        let expected = std::fs::canonicalize(std::env::temp_dir()).expect("temp dir");
        let encoded: String =
            url::form_urlencoded::byte_serialize(expected.to_string_lossy().as_bytes()).collect();

        let (q_parts, _) = axum::http::Request::builder()
            .uri(format!("/mcp/project?root={encoded}"))
            .body(())
            .unwrap()
            .into_parts();
        assert_eq!(
            project_root_from_http_parts(&q_parts).unwrap(),
            Some(expected.clone())
        );

        let (h_parts, _) = axum::http::Request::builder()
            .uri("/mcp/project")
            .header("x-project-root", expected.to_string_lossy().as_ref())
            .body(())
            .unwrap()
            .into_parts();
        assert_eq!(
            project_root_from_http_parts(&h_parts).unwrap(),
            Some(expected)
        );

        let (bad_parts, _) = axum::http::Request::builder()
            .uri("/mcp/project?root=/definitely/missing/dir/12345")
            .body(())
            .unwrap()
            .into_parts();
        assert!(project_root_from_http_parts(&bad_parts).is_err());
    }

    #[test]
    fn bearer_comparison_is_exact() {
        let token = AuthToken {
            digest: Sha256::digest(b"abcdefghijklmnopqrstuvwxyz012345").into(),
        };
        let good = HeaderValue::from_static("Bearer abcdefghijklmnopqrstuvwxyz012345");
        let bad = HeaderValue::from_static("Bearer abcdefghijklmnopqrstuvwxyz012346");
        assert!(token.accepts(Some(&good)));
        assert!(!token.accepts(Some(&bad)));
        assert!(!token.accepts(None));
    }

    #[cfg(unix)]
    #[test]
    fn token_file_must_be_private_and_not_a_symlink() {
        use std::os::unix::fs::{symlink, PermissionsExt};

        let suffix = format!(
            "{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        );
        let target = std::env::temp_dir().join(format!("memory-token-{suffix}"));
        let link = std::env::temp_dir().join(format!("memory-token-link-{suffix}"));
        std::fs::write(&target, "abcdefghijklmnopqrstuvwxyz012345\n").expect("write token");
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o644))
            .expect("chmod public");
        assert!(AuthToken::read(&target).is_err());

        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o600))
            .expect("chmod private");
        symlink(&target, &link).expect("create token symlink");
        assert!(AuthToken::read(&link).is_err());

        std::fs::remove_file(&link).expect("remove token symlink");
        std::fs::remove_file(&target).expect("remove token");
    }
}
