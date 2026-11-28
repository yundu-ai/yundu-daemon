//! Daemon 与控制面之间的 WebSocket 协议消息结构。

use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DaemonToServerMsg {
    Register {
        workspace_id: Uuid,
        machine_id: String,
        hostname: String,
        os_arch: String,
        cli_version: String,
        tools: Value,
        max_concurrent_runs: Option<i32>,
    },
    Heartbeat {
        tools: Option<Value>,
        active_run_ids: Vec<Uuid>,
    },
    RunStarted {
        run_id: Uuid,
        branch_name: Option<String>,
    },
    RunEvent {
        run_id: Uuid,
        seq: i64,
        kind: String,
        payload: Value,
    },
    RunCompleted {
        run_id: Uuid,
        branch_name: Option<String>,
        pr_url: Option<String>,
        diff_summary: Option<Value>,
        estimated_cost_micro: Option<i64>,
        summary_comment: Option<String>,
    },
    RunFailed {
        run_id: Uuid,
        reason: String,
        estimated_cost_micro: Option<i64>,
    },
    RunCancelled {
        run_id: Uuid,
    },
    KeyAck {
        agent_id: Uuid,
    },
}

#[derive(Debug, Clone, Deserialize)]
pub struct DispatchRunPayload {
    pub run_id: Uuid,
    pub workspace_id: Uuid,
    pub issue_id: Uuid,
    pub issue_key: String,
    pub title: String,
    pub description: String,
    pub prompt_context: String,
    pub repo_slug: Option<String>,
    pub default_branch: String,
    pub base_branch: Option<String>,
    pub agent_id: Uuid,
    pub adapter_kind: String,
    pub model: Option<String>,
    pub billing_mode: String,
    pub max_duration_secs: i32,
    pub daily_budget_micro: Option<i64>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerToDaemonMsg {
    Registered {
        runtime_node_id: Uuid,
        workspace_id: Uuid,
    },
    Pong {
        server_time: String,
    },
    DispatchRun(Box<DispatchRunPayload>),
    CancelRun {
        run_id: Uuid,
        reason: String,
    },
    DeliverKey {
        agent_id: Uuid,
        api_key: String,
        base_url: String,
    },
    Error {
        message: String,
    },
}
