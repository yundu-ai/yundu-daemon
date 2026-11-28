//! 跨平台子进程组隔离、存活检测与两阶段优雅停止/整树强杀。

use serde::Serialize;
use std::time::{Duration, Instant};
use tokio::process::Command;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StopOutcome {
    StoppedGracefully,
    KilledAfterTimeout,
    KilledForced,
    NotRunning,
}

pub fn configure_process_group(cmd: &mut Command) {
    #[cfg(unix)]
    {
        cmd.process_group(0);
    }
    #[cfg(not(unix))]
    {
        let _ = cmd;
    }
}

pub fn is_process_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    #[cfg(unix)]
    {
        std::process::Command::new("kill")
            .args(["-s", "0", "--", &pid.to_string()])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }
    #[cfg(windows)]
    {
        std::process::Command::new("tasklist")
            .args(["/FI", &format!("PID eq {pid}"), "/NH"])
            .output()
            .is_ok_and(|out| {
                out.status.success()
                    && String::from_utf8_lossy(&out.stdout).contains(&pid.to_string())
            })
    }
}

/// 两阶段停止进程：优先发送 SIGTERM 等待优雅退出，超时或指定 `force` 时升级强杀整棵进程树。
pub fn stop_gracefully(pid: u32, timeout: Duration, force: bool) -> StopOutcome {
    if !is_process_alive(pid) {
        return StopOutcome::NotRunning;
    }
    if force {
        kill_process_tree(pid);
        return StopOutcome::KilledForced;
    }
    #[cfg(unix)]
    {
        let _ = std::process::Command::new("kill")
            .args(["-s", "TERM", "--", &pid.to_string()])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("taskkill")
            .args(["/T", "/PID", &pid.to_string()])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }

    let start = Instant::now();
    while start.elapsed() < timeout {
        if !is_process_alive(pid) {
            return StopOutcome::StoppedGracefully;
        }
        std::thread::sleep(Duration::from_millis(100));
    }

    kill_process_tree(pid);
    StopOutcome::KilledAfterTimeout
}

/// 跨平台清理整个子进程树（Unix 进程组 `-pgid`；Windows `taskkill /F /T /PID`）。
pub fn kill_process_tree(pid: u32) {
    #[cfg(unix)]
    {
        let pgid = format!("-{pid}");
        // Use POSIX `--` option terminator so Linux util-linux/procps `kill`
        // treats `-<pgid>` as a negative process group ID instead of an option flag.
        let _ = std::process::Command::new("kill")
            .args(["-s", "KILL", "--", &pgid])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
        let _ = std::process::Command::new("kill")
            .args(["-s", "KILL", "--", &pid.to_string()])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("taskkill")
            .args(["/F", "/T", "/PID", &pid.to_string()])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }
}
