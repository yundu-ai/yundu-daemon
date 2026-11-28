//! `yundu daemon start|stop|restart|status|logs|disk-usage` 命令实现。

use super::{
    error::{CliError, CliResult},
    output::Output,
    DaemonAction,
};
use crate::{
    adapters::{is_process_alive, probe_installed_tools, stop_gracefully, StopOutcome},
    auth::{DataDir, Vault},
    config::{ConfigOverrides, ConfigStore},
    workspace::RepoStore,
    ws::{run_daemon_loop, WsConfig},
};
use serde::Serialize;
use serde_json::json;
use std::{
    fs::{self, File},
    io::{Read, Seek, SeekFrom},
    time::Duration,
};
use tokio::sync::oneshot;
use uuid::Uuid;

#[derive(Debug, Clone, Serialize)]
pub struct DaemonProcessInfo {
    pub running: bool,
    pub pid: Option<u32>,
    pub stale_pid_file: bool,
}

pub fn inspect_daemon(dir: &DataDir) -> DaemonProcessInfo {
    let pid_path = dir.pid_path();
    let Ok(raw) = fs::read_to_string(&pid_path) else {
        return DaemonProcessInfo {
            running: false,
            pid: None,
            stale_pid_file: false,
        };
    };
    let Ok(pid) = raw.trim().parse::<u32>() else {
        return DaemonProcessInfo {
            running: false,
            pid: None,
            stale_pid_file: true,
        };
    };
    if is_process_alive(pid) {
        DaemonProcessInfo {
            running: true,
            pid: Some(pid),
            stale_pid_file: false,
        }
    } else {
        DaemonProcessInfo {
            running: false,
            pid: Some(pid),
            stale_pid_file: true,
        }
    }
}

pub async fn handle(dir: DataDir, action: DaemonAction, out: Output) -> CliResult {
    match action {
        DaemonAction::Start {
            foreground,
            server,
            workspace,
            max_concurrent,
        } => start(dir, foreground, server, workspace, max_concurrent, out).await,
        DaemonAction::Stop { timeout, force } => stop(&dir, timeout, force, out),
        DaemonAction::Restart {
            server,
            workspace,
            max_concurrent,
            timeout,
        } => {
            let info = inspect_daemon(&dir);
            if info.running {
                if let Some(pid) = info.pid {
                    let _ = stop_gracefully(pid, Duration::from_secs(timeout.max(1)), false);
                }
            }
            let _ = fs::remove_file(dir.pid_path());
            start(dir, false, server, workspace, max_concurrent, out).await
        }
        DaemonAction::Status => status(&dir, out),
        DaemonAction::Logs { lines, follow, run } => logs(&dir, lines, follow, run, out).await,
        DaemonAction::DiskUsage => disk_usage(&dir, out),
    }
}

async fn start(
    dir: DataDir,
    foreground: bool,
    server: Option<String>,
    workspace: Option<Uuid>,
    max_concurrent: Option<usize>,
    out: Output,
) -> CliResult {
    let proc_info = inspect_daemon(&dir);
    if proc_info.running {
        return Err(CliError::conflict(
            format!(
                "yundu 守护进程已在运行中（PID {}）",
                proc_info.pid.unwrap_or_default()
            ),
            Some("如需重启请执行 `yundu daemon restart`，或运行 `yundu status` 查看详情"),
        ));
    }
    if proc_info.stale_pid_file {
        let _ = fs::remove_file(dir.pid_path());
    }

    let vault_store = Vault::new(&dir);
    let (auth, vault_data) = vault_store.resolve_auth()?;
    let token = auth.token.ok_or_else(|| {
        CliError::auth(
            "尚未配置设备访问令牌",
            Some("请先执行 `yundu auth login` 或设置环境变量 YUNDU_DEVICE_TOKEN"),
        )
    })?;
    let eff = ConfigStore::new(&dir)
        .resolve(
            &ConfigOverrides {
                server_url: server.clone(),
                workspace_id: workspace,
                max_concurrent_runs: max_concurrent,
            },
            &vault_data,
        )
        .map_err(|e| CliError::invalid(e.to_string(), None))?;
    let ws_id = eff.workspace_id.value.ok_or_else(|| {
        CliError::invalid(
            "未指定目标工作区 ID",
            Some("请通过 `--workspace <UUID>`、环境变量 YUNDU_WORKSPACE_ID 或 `yundu config set workspace_id <UUID>` 配置"),
        )
    })?;
    let concurrency = eff.max_concurrent_runs.value;
    let server_url = eff.server_url.value;

    if !foreground {
        let exe = std::env::current_exe().map_err(|e| CliError::runtime(e.to_string(), None))?;
        let log_file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.daemon_log_path())
            .map_err(|e| CliError::runtime(format!("无法打开日志文件: {e}"), None))?;
        let mut cmd = std::process::Command::new(exe);
        cmd.args([
            "--home",
            &dir.root().display().to_string(),
            "daemon",
            "start",
            "--foreground",
            "--server",
            &server_url,
            "--workspace",
            &ws_id.to_string(),
            "--max-concurrent",
            &concurrency.to_string(),
        ]);
        let child = cmd
            .stdout(
                log_file
                    .try_clone()
                    .map_err(|e| CliError::runtime(e.to_string(), None))?,
            )
            .stderr(log_file)
            .spawn()
            .map_err(|e| CliError::runtime(format!("后台拉起守护进程失败: {e}"), None))?;
        fs::write(dir.pid_path(), child.id().to_string())
            .map_err(|e| CliError::runtime(e.to_string(), None))?;

        if out.json {
            out.print_json(&json!({
                "started": true,
                "pid": child.id(),
                "server_url": server_url,
                "workspace_id": ws_id,
                "max_concurrent_runs": concurrency,
                "log_path": dir.daemon_log_path().display().to_string(),
            }));
        } else {
            println!(
                "{} yundu 守护进程已在后台启动（PID {}）。",
                out.style_ok("OK"),
                child.id()
            );
            println!("日志文件: {}", dir.daemon_log_path().display());
        }
        return Ok(());
    }

    let pid_path = dir.pid_path();
    fs::write(&pid_path, std::process::id().to_string())
        .map_err(|e| CliError::runtime(e.to_string(), None))?;
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    tokio::spawn(async move {
        wait_shutdown_signal().await;
        let _ = shutdown_tx.send(());
    });

    out.note(&format!(
        "yundu 守护进程正在前台运行（PID {}，工作区 {ws_id}，最大并发 {concurrency}）...",
        std::process::id()
    ));
    let res = run_daemon_loop(
        dir,
        WsConfig {
            server_url,
            workspace_id: ws_id,
            device_token: token,
            max_concurrent_runs: concurrency,
            heartbeat_interval: Duration::from_secs(15),
        },
        shutdown_rx,
    )
    .await;
    let _ = fs::remove_file(pid_path);
    res.map_err(|e| CliError::runtime(e.to_string(), None))
}

fn stop(dir: &DataDir, timeout_secs: u64, force: bool, out: Output) -> CliResult {
    let info = inspect_daemon(dir);
    let outcome = match info.pid {
        Some(pid) if info.running => {
            stop_gracefully(pid, Duration::from_secs(timeout_secs.max(1)), force)
        }
        _ => StopOutcome::NotRunning,
    };
    let _ = fs::remove_file(dir.pid_path());

    if out.json {
        out.print_json(&json!({
            "outcome": outcome,
            "pid": info.pid,
            "stale_pid_cleaned": info.stale_pid_file,
        }));
    } else {
        match outcome {
            StopOutcome::StoppedGracefully => {
                println!(
                    "已优雅停止 yundu 守护进程（PID {}）。",
                    info.pid.unwrap_or_default()
                );
            }
            StopOutcome::KilledAfterTimeout => {
                println!(
                    "等待超时，已强制停止 yundu 守护进程（PID {}）。",
                    info.pid.unwrap_or_default()
                );
            }
            StopOutcome::KilledForced => {
                println!(
                    "已强制停止 yundu 守护进程（PID {}）。",
                    info.pid.unwrap_or_default()
                );
            }
            StopOutcome::NotRunning => {
                if info.stale_pid_file {
                    println!("未检测到存活进程，已清理陈旧的 daemon.pid 文件。");
                } else {
                    println!("未检测到运行中的 yundu 守护进程。");
                }
            }
        }
    }
    Ok(())
}

pub fn status(dir: &DataDir, out: Output) -> CliResult {
    let (auth, vault) = Vault::new(dir).resolve_auth()?;
    let cfg = ConfigStore::new(dir)
        .resolve(&ConfigOverrides::default(), &vault)
        .map_err(|e| CliError::invalid(e.to_string(), None))?;
    let repos = RepoStore::new(dir).load()?;
    let tools = probe_installed_tools();
    let daemon = inspect_daemon(dir);

    let payload = json!({
        "version": env!("CARGO_PKG_VERSION"),
        "home_dir": dir.root().display().to_string(),
        "daemon": daemon,
        "authenticated": auth.token.is_some(),
        "auth_source": auth.source,
        "token_prefix": auth.token_prefix,
        "server_url": cfg.server_url.value,
        "workspace_id": cfg.workspace_id.value,
        "max_concurrent_runs": cfg.max_concurrent_runs.value,
        "machine_id": vault.machine_id,
        "registered_repos": repos.repos.len(),
        "tools": tools,
    });
    if out.json {
        out.print_json(&payload);
    } else {
        let daemon_state = if daemon.running {
            out.style_ok(&format!("running (PID {})", daemon.pid.unwrap_or_default()))
        } else if daemon.stale_pid_file {
            out.style_warn("stopped (stale PID file)")
        } else {
            out.style_dim("stopped")
        };
        let auth_state = if auth.token.is_some() {
            out.style_ok(&format!("authenticated ({:?})", auth.source))
        } else {
            out.style_warn("not logged in")
        };
        println!("yundu v{}", env!("CARGO_PKG_VERSION"));
        println!("  daemon:     {daemon_state}");
        println!("  auth:       {auth_state}");
        println!("  server:     {}", cfg.server_url.value);
        println!(
            "  workspace:  {}",
            cfg.workspace_id
                .value
                .map(|u| u.to_string())
                .unwrap_or_else(|| "<unset>".into())
        );
        println!("  repos:      {}", repos.repos.len());
        println!("  tools:      {tools}");
    }
    Ok(())
}

async fn logs(
    dir: &DataDir,
    lines: usize,
    follow: bool,
    run_id: Option<Uuid>,
    out: Output,
) -> CliResult {
    if follow && out.json {
        return Err(CliError::invalid(
            "`--follow` 实时流式模式与单文档 `--json` 互斥",
            Some("请去掉 `--json` 以跟踪实时日志，或去掉 `--follow` 以 JSON 获取最近日志片段"),
        ));
    }
    let path = match run_id {
        Some(id) => dir.existing_run_log_path(id),
        None => dir.daemon_log_path(),
    };
    if !path.exists() {
        if out.json {
            out.print_json(&json!({
                "path": path.display().to_string(),
                "exists": false,
                "lines": [],
            }));
            return Ok(());
        }
        return Err(CliError::not_found(
            format!("日志文件不存在: {}", path.display()),
            Some("请确认守护进程已启动过，或检查 `--run <UUID>` 是否正确"),
        ));
    }

    let content = fs::read_to_string(&path).map_err(|e| CliError::runtime(e.to_string(), None))?;
    let all: Vec<&str> = content.lines().collect();
    let start = all.len().saturating_sub(lines);
    let tail: Vec<&str> = all[start..].to_vec();

    if out.json {
        out.print_json(&json!({
            "path": path.display().to_string(),
            "exists": true,
            "total_lines": all.len(),
            "lines": tail,
        }));
        return Ok(());
    }

    for line in &tail {
        println!("{line}");
    }
    if !follow {
        return Ok(());
    }

    let mut pos = content.len() as u64;
    loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => break,
            _ = tokio::time::sleep(Duration::from_millis(250)) => {
                if let Ok(mut f) = File::open(&path) {
                    if let Ok(meta) = f.metadata() {
                        if meta.len() < pos {
                            pos = 0;
                        }
                        if meta.len() > pos && f.seek(SeekFrom::Start(pos)).is_ok() {
                            let mut chunk = String::new();
                            if f.read_to_string(&mut chunk).is_ok() && !chunk.is_empty() {
                                print!("{chunk}");
                                pos = meta.len();
                            }
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

fn disk_usage(dir: &DataDir, out: Output) -> CliResult {
    let usage = dir.disk_usage_breakdown();
    if out.json {
        out.print_json(&usage);
    } else {
        println!("本机数据目录: {}", usage.home_dir);
        println!("  总占用:    {}", format_bytes(usage.total_bytes));
        println!("  runs/:     {}", format_bytes(usage.runs_bytes));
        println!("  worktrees/:{}", format_bytes(usage.worktrees_bytes));
        println!("  daemon.log:{}", format_bytes(usage.daemon_log_bytes));
    }
    Ok(())
}

fn format_bytes(bytes: u64) -> String {
    let mb = bytes as f64 / (1024.0 * 1024.0);
    format!("{mb:.2} MB ({bytes} bytes)")
}

async fn wait_shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        if let Ok(mut sigterm) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = sigterm.recv() => {}
            }
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}
