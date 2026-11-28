//! Claude Code CLI 适配器与 stream-json 事件归一化。

use super::{configure_process_group, AdapterInvocation, CliAdapter, NormalizedLine};
use serde_json::{json, Value};
use tokio::process::Command;

pub struct ClaudeCodeAdapter;

impl CliAdapter for ClaudeCodeAdapter {
    fn kind(&self) -> &'static str {
        "claude_code"
    }

    fn binary_name(&self) -> String {
        std::env::var("YUNDU_CLAUDE_BIN").unwrap_or_else(|_| "claude".into())
    }

    fn build_command(&self, inv: &AdapterInvocation<'_>) -> Command {
        let mut cmd = Command::new(self.binary_name());
        cmd.current_dir(inv.workdir)
            .args(["-p", inv.prompt, "--output-format", "stream-json"]);
        if let Some(model) = inv.model {
            cmd.args(["--model", model]);
        }
        // 严禁把真实云渡 API Key 注入子进程；仅注入单次本地回环代理 URL 与短生命周期令牌。
        if let (Some(base), Some(token)) = (inv.proxy_base_url, inv.proxy_local_token) {
            cmd.env("ANTHROPIC_BASE_URL", base);
            cmd.env("ANTHROPIC_AUTH_TOKEN", token);
            cmd.env("ANTHROPIC_API_KEY", token);
        }
        configure_process_group(&mut cmd);
        cmd
    }

    fn normalize_line(&self, line: &str) -> NormalizedLine {
        if let Ok(val) = serde_json::from_str::<Value>(line) {
            let cost = val
                .get("total_cost_usd")
                .and_then(Value::as_f64)
                .filter(|v| v.is_finite() && *v >= 0.0)
                .map(|usd| (usd * 1_000_000.0).round() as i64);
            let kind = match val.get("type").and_then(Value::as_str) {
                Some("tool_use" | "tool_call") => "tool_call",
                Some("tool_result") => "tool_result",
                Some("error") => "error",
                Some("result") => "summary",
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
