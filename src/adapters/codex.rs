//! Codex CLI 适配器与 JSONL 事件归一化。

use super::{configure_process_group, AdapterInvocation, CliAdapter, NormalizedLine};
use serde_json::{json, Value};
use tokio::process::Command;

pub struct CodexAdapter;

impl CliAdapter for CodexAdapter {
    fn kind(&self) -> &'static str {
        "codex"
    }

    fn binary_name(&self) -> String {
        std::env::var("YUNDU_CODEX_BIN").unwrap_or_else(|_| "codex".into())
    }

    fn build_command(&self, inv: &AdapterInvocation<'_>) -> Command {
        let mut cmd = Command::new(self.binary_name());
        cmd.current_dir(inv.workdir)
            .args(["exec", "--json", inv.prompt]);
        if let Some(model) = inv.model {
            cmd.args(["--model", model]);
        }
        if let (Some(base), Some(token)) = (inv.proxy_base_url, inv.proxy_local_token) {
            let openai_base = format!("{}/v1", base.trim_end_matches('/'));
            cmd.env("OPENAI_BASE_URL", openai_base);
            cmd.env("OPENAI_API_KEY", token);
        }
        configure_process_group(&mut cmd);
        cmd
    }

    fn normalize_line(&self, line: &str) -> NormalizedLine {
        if let Ok(val) = serde_json::from_str::<Value>(line) {
            let cost = val
                .get("cost_micro")
                .and_then(Value::as_i64)
                .filter(|v| *v >= 0);
            let kind = match val.get("type").and_then(Value::as_str) {
                Some("command_execution" | "tool_call") => "tool_call",
                Some("command_output" | "tool_result") => "tool_result",
                Some("error") => "error",
                Some("turn.completed" | "summary") => "summary",
                _ => "text",
            };
            return NormalizedLine {
                kind,
                payload: val,
                estimated_cost_micro: cost,
            };
        }
        NormalizedLine {
            kind: "text",
            payload: json!({"line": line}),
            estimated_cost_micro: None,
        }
    }
}
