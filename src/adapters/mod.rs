//! 统一 `CliAdapter` 抽象、本机工具探测、进程树清理与日志凭据脱敏。

pub mod claude_code;
pub mod codex;
pub mod process;
pub mod scrub;

use serde_json::{json, Value};
use std::path::Path;
use tokio::process::Command;

pub use claude_code::ClaudeCodeAdapter;
pub use codex::CodexAdapter;
pub use process::{
    configure_process_group, is_process_alive, kill_process_tree, stop_gracefully, StopOutcome,
};
pub use scrub::scrub_secrets;

pub struct AdapterInvocation<'a> {
    pub workdir: &'a Path,
    pub prompt: &'a str,
    pub model: Option<&'a str>,
    pub proxy_base_url: Option<&'a str>,
    pub proxy_local_token: Option<&'a str>,
}

pub struct NormalizedLine {
    pub kind: &'static str,
    pub payload: Value,
    pub estimated_cost_micro: Option<i64>,
}

pub trait CliAdapter: Send + Sync {
    fn kind(&self) -> &'static str;
    fn binary_name(&self) -> String;
    fn build_command(&self, inv: &AdapterInvocation<'_>) -> Command;
    fn normalize_line(&self, line: &str) -> NormalizedLine;
}

pub fn resolve_adapter(kind: &str) -> Option<Box<dyn CliAdapter>> {
    match kind {
        "claude_code" => Some(Box::new(ClaudeCodeAdapter)),
        "codex" => Some(Box::new(CodexAdapter)),
        _ => None,
    }
}

/// 探测本机已安装的 Coding CLI 工具及版本号。
pub fn probe_installed_tools() -> Value {
    let mut found = Vec::new();
    for (name, env_var, default_bin) in [
        ("claude_code", "YUNDU_CLAUDE_BIN", "claude"),
        ("codex", "YUNDU_CODEX_BIN", "codex"),
    ] {
        let bin = std::env::var(env_var).unwrap_or_else(|_| default_bin.into());
        if let Ok(out) = std::process::Command::new(&bin).arg("--version").output() {
            if out.status.success() {
                let ver = String::from_utf8_lossy(&out.stdout).trim().to_owned();
                found.push(json!({"kind": name, "binary": bin, "version": ver}));
            }
        }
    }
    Value::Array(found)
}
