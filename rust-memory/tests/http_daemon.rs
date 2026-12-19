//! End-to-end coverage for the authenticated shared HTTP daemon.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use rmcp::model::{
    CallToolRequestParams, ClientCapabilities, ClientInfo, Implementation, ListRootsResult, Root,
};
use rmcp::service::RequestContext;
use rmcp::transport::{
    streamable_http_client::StreamableHttpClientTransportConfig, StreamableHttpClientTransport,
};
use rmcp::{ClientHandler, ErrorData as McpError, RoleClient, ServiceExt};
use url::Url;

const TOKEN: &str = "abcdefghijklmnopqrstuvwxyz0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ";

struct ChildGuard(Child);

impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[derive(Clone)]
struct NoRootClient;

impl ClientHandler for NoRootClient {
    fn get_info(&self) -> ClientInfo {
        ClientInfo::new(
            ClientCapabilities::default(),
            Implementation::new("local-memory-no-roots-test", "1"),
        )
    }
}

#[derive(Clone)]
struct RootClient {
    root: Root,
}

impl ClientHandler for RootClient {
    fn get_info(&self) -> ClientInfo {
        ClientInfo::new(
            ClientCapabilities::builder()
                .enable_roots()
                .enable_roots_list_changed()
                .build(),
            Implementation::new("local-memory-http-test", "1"),
        )
    }

    async fn list_roots(
        &self,
        _context: RequestContext<RoleClient>,
    ) -> Result<ListRootsResult, McpError> {
        Ok(ListRootsResult::new(vec![self.root.clone()]))
    }
}

fn unique_temp_dir(label: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "local-memory-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    ))
}

fn write_private_token(path: &Path) {
    std::fs::write(path, format!("{TOKEN}\n")).expect("write token");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
            .expect("chmod token");
    }
}

async fn wait_for_health(url: &str) {
    let client = reqwest::Client::new();
    for _ in 0..100 {
        if client
            .get(url)
            .send()
            .await
            .is_ok_and(|response| response.status().is_success())
        {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("memory daemon did not become healthy at {url}");
}

async fn connect_project(endpoint: &str, root: &Path) {
    let root_uri = Url::from_directory_path(root)
        .expect("project file URI")
        .to_string();
    let transport = StreamableHttpClientTransport::from_config(
        StreamableHttpClientTransportConfig::with_uri(endpoint).auth_header(TOKEN),
    );
    let client = RootClient {
        root: Root::new(root_uri),
    }
    .serve(transport)
    .await
    .expect("connect project MCP");
    let tools = client.list_all_tools().await.expect("list tools");
    assert_eq!(tools.len(), 8);
    let result = client
        .call_tool(CallToolRequestParams::new("memory_health"))
        .await
        .expect("project health tool");
    assert_ne!(result.is_error, Some(true));
    client.cancel().await.expect("close MCP client");
}

#[tokio::test]
async fn daemon_authenticates_resolves_project_root_and_reconnects() {
    let base = unique_temp_dir("http");
    let project = base.join("project with spaces");
    std::fs::create_dir_all(&project).expect("create project root");
    let token_file = base.join("daemon.token");
    write_private_token(&token_file);
    let global_db = base.join("global.db");

    let probe = std::net::TcpListener::bind("127.0.0.1:0").expect("reserve port");
    let address = probe.local_addr().expect("local address");
    drop(probe);

    let child = Command::new(env!("CARGO_BIN_EXE_local-memory"))
        .arg("serve")
        .arg("--listen")
        .arg(address.to_string())
        .arg("--token-file")
        .arg(&token_file)
        .env("MCP_MEMORY_SQLITE_PATH", &global_db)
        .env("RUST_LOG", "warn")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn memory daemon");
    let guard = ChildGuard(child);

    let base_url = format!("http://{address}");
    wait_for_health(&format!("{base_url}/health")).await;

    let unauthorized = reqwest::Client::new()
        .post(format!("{base_url}/mcp/global"))
        .send()
        .await
        .expect("unauthorized request");
    assert_eq!(unauthorized.status(), reqwest::StatusCode::UNAUTHORIZED);

    let endpoint = format!("{base_url}/mcp/project");
    connect_project(&endpoint, &project).await;
    assert!(project.join(".local-memory/project.db").is_file());

    // A new Streamable HTTP session from a subdirectory anchors to the repo root
    // (marked by `.git`) and reuses the same project DB.
    std::fs::create_dir_all(project.join(".git")).expect("create .git marker");
    let subdir = project.join("crates/subcrate");
    std::fs::create_dir_all(&subdir).expect("create subdir");
    connect_project(&endpoint, &subdir).await;
    assert!(
        !subdir.join(".local-memory/project.db").exists(),
        "subdirectory root must anchor to enclosing repo root"
    );

    // A client advertising no `roots` capability fails immediately instead of hanging.
    let start = std::time::Instant::now();
    let transport = StreamableHttpClientTransport::from_config(
        StreamableHttpClientTransportConfig::with_uri(endpoint.as_str()).auth_header(TOKEN),
    );
    let no_root_client = NoRootClient
        .serve(transport)
        .await
        .expect("connect no-root client");
    let err = no_root_client
        .call_tool(CallToolRequestParams::new("memory_health"))
        .await
        .expect_err("project tool call without roots capability must fail fast");
    assert!(
        start.elapsed() < Duration::from_secs(2),
        "no-roots rejection took too long: {:?} ({err:?})",
        start.elapsed()
    );
    no_root_client.cancel().await.expect("close no-root client");

    // A client WITHOUT `roots` capability succeeds when `?root=<dir>` is supplied
    // on the endpoint URL, and subdirectory paths still anchor to the repo root.
    let encoded_subdir: String =
        url::form_urlencoded::byte_serialize(subdir.to_string_lossy().as_bytes()).collect();
    let query_endpoint = format!("{endpoint}?root={encoded_subdir}");
    let query_transport = StreamableHttpClientTransport::from_config(
        StreamableHttpClientTransportConfig::with_uri(query_endpoint).auth_header(TOKEN),
    );
    let query_client = NoRootClient
        .serve(query_transport)
        .await
        .expect("connect query-root client");
    let health = query_client
        .call_tool(CallToolRequestParams::new("memory_health"))
        .await
        .expect("project health via ?root= fallback");
    assert_ne!(health.is_error, Some(true));
    assert!(!subdir.join(".local-memory/project.db").exists());
    query_client.cancel().await.expect("close query-root client");

    drop(guard);
    std::fs::remove_dir_all(&base).expect("remove test directory");
}
