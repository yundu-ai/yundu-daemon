use axum::{
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        State,
    },
    http::{HeaderMap, StatusCode},
    response::IntoResponse,
    routing::{get, post},
    Json, Router,
};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::{
    fs,
    future::IntoFuture,
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
    time::Duration,
};
use tokio::sync::{mpsc, oneshot, Mutex};
use uuid::Uuid;
use yundu_daemon::{
    auth::DataDir,
    workspace::RepoStore,
    ws::{run_daemon_loop, WsConfig},
};

struct TempDir(PathBuf);
impl TempDir {
    fn new(label: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "yundu-daemon-standalone-{label}-{}",
            Uuid::new_v4().simple()
        ));
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
    fn path(&self) -> &Path {
        &self.0
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn init_temp_git_repo(dir: &Path) {
    for args in [
        &["init", "-b", "main"][..],
        &["config", "user.email", "test@yundu.dev"][..],
        &["config", "user.name", "Yundu Test"][..],
    ] {
        let status = Command::new("git")
            .current_dir(dir)
            .args(args)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?} failed");
    }
    fs::write(dir.join("README.md"), "# Demo\n").unwrap();
    for args in [&["add", "."][..], &["commit", "-m", "init"][..]] {
        let status = Command::new("git")
            .current_dir(dir)
            .args(args)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?} failed");
    }
}

fn write_executable(path: &Path, script: &str) {
    fs::write(path, script).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }
}

#[derive(Clone)]
struct MockControlState {
    expected_token: String,
    workspace_id: Uuid,
    received: Arc<Mutex<Vec<Value>>>,
    outgoing: Arc<Mutex<Option<mpsc::UnboundedSender<Value>>>>,
}

async fn ws_handler(
    ws: WebSocketUpgrade,
    headers: HeaderMap,
    State(state): State<MockControlState>,
) -> impl IntoResponse {
    let auth = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if auth != format!("Bearer {}", state.expected_token) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    ws.on_upgrade(move |socket| handle_ws(socket, state))
}

async fn handle_ws(socket: WebSocket, state: MockControlState) {
    let (mut ws_tx, mut ws_rx) = socket.split();
    let (tx, mut rx) = mpsc::unbounded_channel::<Value>();
    *state.outgoing.lock().await = Some(tx.clone());

    let writer = tokio::spawn(async move {
        while let Some(msg) = rx.recv().await {
            if ws_tx
                .send(Message::Text(msg.to_string().into()))
                .await
                .is_err()
            {
                break;
            }
        }
    });

    while let Some(Ok(frame)) = ws_rx.next().await {
        if let Message::Text(text) = frame {
            if let Ok(val) = serde_json::from_str::<Value>(&text) {
                let kind = val
                    .get("type")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                state.received.lock().await.push(val);
                if kind == "register" {
                    let _ = tx.send(json!({
                        "type": "registered",
                        "runtime_node_id": Uuid::new_v4(),
                        "workspace_id": state.workspace_id,
                    }));
                } else if kind == "heartbeat" {
                    let _ = tx.send(json!({
                        "type": "pong",
                        "server_time": "2026-11-28T00:00:00Z",
                    }));
                }
            }
        }
    }
    drop(tx);
    let _ = writer.await;
}

#[derive(Clone)]
struct MockGatewayState {
    captured: Arc<Mutex<Vec<(String, String)>>>,
}

async fn mock_chat(State(state): State<MockGatewayState>, headers: HeaderMap) -> Json<Value> {
    let auth = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_owned();
    let run_id = headers
        .get("x-yundu-run-id")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_owned();
    state.captured.lock().await.push((auth, run_id));
    Json(json!({"id": "chatcmpl-mock", "choices": []}))
}

fn dispatch_run_msg(
    workspace_id: Uuid,
    run_id: Uuid,
    issue_key: &str,
    repo_slug: &str,
    agent_id: Uuid,
    adapter_kind: &str,
    billing_mode: &str,
) -> Value {
    json!({
        "type": "dispatch_run",
        "run_id": run_id,
        "workspace_id": workspace_id,
        "issue_id": Uuid::new_v4(),
        "issue_key": issue_key,
        "title": format!("Task {issue_key}"),
        "description": "Integration test task",
        "prompt_context": "",
        "repo_slug": repo_slug,
        "default_branch": "main",
        "base_branch": null,
        "agent_id": agent_id,
        "adapter_kind": adapter_kind,
        "model": null,
        "billing_mode": billing_mode,
        "max_duration_secs": 60,
        "daily_budget_micro": null
    })
}

async fn wait_for_msg<F>(received: &Arc<Mutex<Vec<Value>>>, pred: F) -> Value
where
    F: Fn(&Value) -> bool,
{
    for _ in 0..80 {
        {
            let list = received.lock().await;
            if let Some(found) = list.iter().find(|v| pred(v)) {
                return found.clone();
            }
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let snapshot = received.lock().await.clone();
    panic!("timed out waiting for daemon WS message; received={snapshot:?}");
}

#[tokio::test]
async fn daemon_full_lifecycle_proxy_isolation_scrubbing_allowlist_and_cancel() {
    let workspace_id = Uuid::new_v4();
    let device_token = "yda_standalone_test_token_123456";
    let real_api_key = "sk-real-secret-998877665544";

    let received = Arc::new(Mutex::new(Vec::<Value>::new()));
    let outgoing = Arc::new(Mutex::new(None::<mpsc::UnboundedSender<Value>>));
    let control_state = MockControlState {
        expected_token: device_token.into(),
        workspace_id,
        received: received.clone(),
        outgoing: outgoing.clone(),
    };
    let control_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let control_base = format!("http://{}", control_listener.local_addr().unwrap());
    let control_srv = tokio::spawn(
        axum::serve(
            control_listener,
            Router::new()
                .route("/api/agents/daemon/ws", get(ws_handler))
                .with_state(control_state),
        )
        .into_future(),
    );

    let captured_calls = Arc::new(Mutex::new(Vec::<(String, String)>::new()));
    let gw_state = MockGatewayState {
        captured: captured_calls.clone(),
    };
    let gw_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let gw_base = format!("http://{}", gw_listener.local_addr().unwrap());
    let gw_srv = tokio::spawn(
        axum::serve(
            gw_listener,
            Router::new()
                .route("/v1/chat/completions", post(mock_chat))
                .with_state(gw_state),
        )
        .into_future(),
    );

    let tmp = TempDir::new("e2e");
    let repo_dir = tmp.path().join("demo-repo");
    fs::create_dir_all(&repo_dir).unwrap();
    init_temp_git_repo(&repo_dir);

    let daemon_home = tmp.path().join("daemon-home");
    let dir = DataDir::open(Some(daemon_home.clone())).unwrap();
    RepoStore::new(&dir)
        .register("yundu-ai/demo", &repo_dir)
        .unwrap();

    let env_dump_path = tmp.path().join("child-env.txt");
    let fake_claude = tmp.path().join("fake-claude.sh");
    write_executable(
        &fake_claude,
        &format!(
            r#"#!/bin/sh
set -eu
if [ "${{1:-}}" = "--version" ]; then echo "claude-fake 1.0.0"; exit 0; fi
env > "{env_dump}"
echo '{{"type":"text","line":"leaked secret sk-leaked1234567890"}}'
curl -fsS -X POST "$ANTHROPIC_BASE_URL/v1/chat/completions" \
  -H "Authorization: Bearer $ANTHROPIC_AUTH_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{{"model":"gpt-test","messages":[{{"role":"user","content":"hi"}}]}}' >/dev/null
echo "added line" >> README.md
echo '{{"type":"result","total_cost_usd":0.015,"pr":"https://github.com/yundu-ai/demo/pull/42"}}'
"#,
            env_dump = env_dump_path.display()
        ),
    );

    let grandchild_pid_file = tmp.path().join("grandchild.pid");
    let fake_codex = tmp.path().join("fake-codex.sh");
    write_executable(
        &fake_codex,
        &format!(
            r#"#!/bin/sh
if [ "${{1:-}}" = "--version" ]; then echo "codex-fake 1.0.0"; exit 0; fi
sleep 30 &
echo $! > "{pid_file}"
echo '{{"type":"text","line":"codex started slow task"}}'
wait
"#,
            pid_file = grandchild_pid_file.display()
        ),
    );
    std::env::set_var("YUNDU_CLAUDE_BIN", &fake_claude);
    std::env::set_var("YUNDU_CODEX_BIN", &fake_codex);

    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let daemon_handle = tokio::spawn(run_daemon_loop(
        dir,
        WsConfig {
            server_url: control_base,
            workspace_id,
            device_token: device_token.into(),
            max_concurrent_runs: 4,
            heartbeat_interval: Duration::from_secs(2),
        },
        shutdown_rx,
    ));

    wait_for_msg(&received, |v| v["type"] == "register").await;
    let send_ws = |msg: Value| {
        let outgoing = outgoing.clone();
        async move {
            let guard = outgoing.lock().await;
            guard.as_ref().unwrap().send(msg).unwrap();
        }
    };

    // 1. Deliver encrypted agent key and confirm key_ack.
    let agent_id = Uuid::new_v4();
    send_ws(json!({
        "type": "deliver_key",
        "agent_id": agent_id,
        "api_key": real_api_key,
        "base_url": format!("{gw_base}/v1"),
    }))
    .await;
    wait_for_msg(&received, |v| {
        v["type"] == "key_ack" && v["agent_id"] == agent_id.to_string()
    })
    .await;

    // 2. Dispatch Claude run using yundu_key via loopback proxy.
    let run_id = Uuid::new_v4();
    send_ws(dispatch_run_msg(
        workspace_id,
        run_id,
        "DEMO-1",
        "yundu-ai/demo",
        agent_id,
        "claude_code",
        "yundu_key",
    ))
    .await;

    let completed = wait_for_msg(&received, |v| {
        v["type"] == "run_completed" && v["run_id"] == run_id.to_string()
    })
    .await;
    assert!(completed["branch_name"]
        .as_str()
        .unwrap()
        .starts_with("yundu/DEMO-1-"));
    assert_eq!(
        completed["pr_url"],
        "https://github.com/yundu-ai/demo/pull/42"
    );
    assert_eq!(completed["diff_summary"]["files"], 1);
    assert_eq!(completed["estimated_cost_micro"], 15_000);

    let child_env = fs::read_to_string(&env_dump_path).unwrap();
    assert!(!child_env.contains(real_api_key));
    assert!(child_env.contains("ydlocal_"));

    let calls = captured_calls.lock().await;
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, format!("Bearer {real_api_key}"));
    assert_eq!(calls[0].1, run_id.to_string());
    drop(calls);

    let all_events = serde_json::to_string(&*received.lock().await).unwrap();
    assert!(!all_events.contains("sk-leaked1234567890"));
    assert!(all_events.contains("[REDACTED]"));
    assert!(daemon_home
        .join("runs")
        .join(run_id.to_string())
        .join("raw.log")
        .exists());

    // 3. Unbound agent in yundu_key mode fails fast.
    let missing_key_run = Uuid::new_v4();
    send_ws(dispatch_run_msg(
        workspace_id,
        missing_key_run,
        "DEMO-2",
        "yundu-ai/demo",
        Uuid::new_v4(),
        "claude_code",
        "yundu_key",
    ))
    .await;
    wait_for_msg(&received, |v| {
        v["type"] == "run_failed" && v["run_id"] == missing_key_run.to_string()
    })
    .await;

    // 4. Disallowed traversal repo slug rejected by allowlist.
    let rogue_run = Uuid::new_v4();
    send_ws(dispatch_run_msg(
        workspace_id,
        rogue_run,
        "DEMO-3",
        "../../../etc",
        agent_id,
        "claude_code",
        "local_cli",
    ))
    .await;
    wait_for_msg(&received, |v| {
        v["type"] == "run_failed" && v["run_id"] == rogue_run.to_string()
    })
    .await;

    // 5. Cancelling a slow Codex run terminates spawned grandchild process tree.
    let slow_run = Uuid::new_v4();
    send_ws(dispatch_run_msg(
        workspace_id,
        slow_run,
        "DEMO-4",
        "yundu-ai/demo",
        Uuid::new_v4(),
        "codex",
        "local_cli",
    ))
    .await;

    for _ in 0..50 {
        if grandchild_pid_file.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let grandchild_pid: u32 = fs::read_to_string(&grandchild_pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    send_ws(json!({
        "type": "cancel_run",
        "run_id": slow_run,
        "reason": "user_cancelled"
    }))
    .await;
    wait_for_msg(&received, |v| {
        v["type"] == "run_cancelled" && v["run_id"] == slow_run.to_string()
    })
    .await;

    #[cfg(unix)]
    {
        let mut alive = true;
        for _ in 0..30 {
            alive = Command::new("kill")
                .args(["-0", &grandchild_pid.to_string()])
                .status()
                .is_ok_and(|s| s.success());
            if !alive {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(
            !alive,
            "cancelling run must terminate grandchild process {grandchild_pid}"
        );
    }

    let _ = shutdown_tx.send(());
    let _ = daemon_handle.await;
    control_srv.abort();
    gw_srv.abort();
}

#[test]
fn binary_reports_package_version_offline() {
    let out = Command::new(env!("CARGO_BIN_EXE_yundu"))
        .arg("--version")
        .output()
        .unwrap();
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains(env!("CARGO_PKG_VERSION")),
        "stdout={stdout}"
    );
}
