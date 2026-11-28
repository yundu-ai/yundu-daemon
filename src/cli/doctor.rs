//! `yundu doctor` 全链路体检与 `yundu completions` Shell 补全生成。

use super::{
    daemon::inspect_daemon,
    error::{CliError, CliResult},
    output::Output,
    Cli,
};
use crate::{
    adapters::probe_installed_tools,
    auth::{DataDir, Vault},
    config::{ConfigOverrides, ConfigStore},
    workspace::RepoStore,
};
use clap::CommandFactory;
use clap_complete::{generate, Shell};
use serde_json::{json, Value};
use std::{
    io,
    time::{Duration, Instant},
};

pub async fn run(dir: &DataDir, offline: bool, out: Output) -> CliResult {
    let git_out = std::process::Command::new("git").arg("--version").output();
    let (git_ok, git_version) = match git_out {
        Ok(o) if o.status.success() => (
            true,
            Some(String::from_utf8_lossy(&o.stdout).trim().to_owned()),
        ),
        _ => (false, None),
    };

    let (auth, vault) = Vault::new(dir).resolve_auth()?;
    let cfg = ConfigStore::new(dir)
        .resolve(&ConfigOverrides::default(), &vault)
        .map_err(|e| CliError::invalid(e.to_string(), None))?;
    let repos = RepoStore::new(dir).load()?;
    let tools = probe_installed_tools();
    let daemon = inspect_daemon(dir);

    let server_check = if offline {
        json!({
            "url": cfg.server_url.value,
            "skipped": true,
            "reachable": Value::Null,
        })
    } else {
        probe_server_health(&cfg.server_url.value).await
    };
    let server_reachable = server_check["reachable"].as_bool().unwrap_or(false);

    let update_check = if offline {
        json!({
            "skipped": true,
            "latest_version": Value::Null,
            "update_available": false,
        })
    } else {
        probe_latest_version(&cfg.downloads_base_url.value).await
    };

    let mut next_steps = Vec::<String>::new();
    if !git_ok {
        next_steps.push("安装 Git 并确保 `git` 在 PATH 中可用".into());
    }
    if auth.token.is_none() {
        next_steps.push("yundu auth login".into());
    }
    if cfg.workspace_id.value.is_none() {
        next_steps.push("yundu config set workspace_id <WORKSPACE_UUID>".into());
    }
    if repos.repos.is_empty() {
        next_steps.push("yundu repo add /path/to/local/repo".into());
    }
    if !offline && !server_reachable {
        next_steps.push(format!(
            "检查网络或服务端状态（目标：{}）",
            cfg.server_url.value
        ));
    }
    if daemon.stale_pid_file {
        next_steps.push("yundu daemon stop".into());
    } else if !daemon.running && auth.token.is_some() && cfg.workspace_id.value.is_some() {
        next_steps.push("yundu daemon start".into());
    }

    let ready = git_ok
        && auth.token.is_some()
        && cfg.workspace_id.value.is_some()
        && (offline || server_reachable);

    let report = json!({
        "version": env!("CARGO_PKG_VERSION"),
        "offline": offline,
        "ready": ready,
        "home_dir": dir.root().display().to_string(),
        "config_path": dir.config_path().display().to_string(),
        "auth": {
            "authenticated": auth.token.is_some(),
            "source": auth.source,
            "token_prefix": auth.token_prefix,
        },
        "config": cfg,
        "server": server_check,
        "daemon": daemon,
        "git": {
            "available": git_ok,
            "version": git_version,
        },
        "tools": tools,
        "repos": {
            "count": repos.repos.len(),
        },
        "update": update_check,
        "next_steps": next_steps,
    });

    if out.json {
        out.print_json(&report);
    } else {
        println!(
            "yundu doctor (v{}) — {}",
            env!("CARGO_PKG_VERSION"),
            if ready {
                out.style_ok("READY")
            } else {
                out.style_warn("ACTION NEEDED")
            }
        );
        println!(
            "  Git:        {}",
            git_version
                .as_deref()
                .map(|v| out.style_ok(v))
                .unwrap_or_else(|| out.style_warn("未检测到"))
        );
        println!(
            "  登录凭据:   {}",
            if auth.token.is_some() {
                out.style_ok(&format!(
                    "已配置 ({:?}, {})",
                    auth.source,
                    auth.token_prefix.as_deref().unwrap_or("***")
                ))
            } else {
                out.style_warn("未登录 (missing)")
            }
        );
        println!(
            "  工作区:     {}",
            cfg.workspace_id
                .value
                .map(|u| out.style_ok(&format!("{u} ({:?})", cfg.workspace_id.source)))
                .unwrap_or_else(|| out.style_warn("未配置"))
        );
        println!(
            "  服务端:     {}",
            if offline {
                out.style_dim(&format!("{} (offline skipped)", cfg.server_url.value))
            } else if server_reachable {
                out.style_ok(&format!(
                    "{} (HTTP {}, {} ms)",
                    cfg.server_url.value,
                    server_check["status_code"].as_u64().unwrap_or(200),
                    server_check["latency_ms"].as_u64().unwrap_or(0)
                ))
            } else {
                out.style_warn(&format!(
                    "{} (不可达: {})",
                    cfg.server_url.value,
                    server_check["error"].as_str().unwrap_or("unknown")
                ))
            }
        );
        println!(
            "  守护进程:   {}",
            if daemon.running {
                out.style_ok(&format!("运行中 (PID {})", daemon.pid.unwrap_or_default()))
            } else if daemon.stale_pid_file {
                out.style_warn("已停止（检测到陈旧 daemon.pid）")
            } else {
                out.style_dim("未运行")
            }
        );
        println!("  白名单仓库: {} 个", repos.repos.len());
        println!("  本地 CLI:   {tools}");
        if update_check["update_available"].as_bool().unwrap_or(false) {
            if let Some(latest) = update_check["latest_version"].as_str() {
                out.note(&format!(
                    "提示：发现新版本 yundu {latest}（当前 {}），可运行 `brew upgrade yundu-daemon` 或重新运行安装脚本升级。",
                    env!("CARGO_PKG_VERSION")
                ));
            }
        }
        if !next_steps.is_empty() {
            println!("\n建议下一步:");
            for step in &next_steps {
                println!("  - {step}");
            }
        }
    }
    Ok(())
}

pub fn completions(shell: Shell) -> CliResult {
    let mut cmd = Cli::command();
    generate(shell, &mut cmd, "yundu", &mut io::stdout());
    Ok(())
}

async fn probe_server_health(base_url: &str) -> Value {
    let url = format!("{}/healthz", base_url.trim_end_matches('/'));
    let Ok(client) = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(4))
        .build()
    else {
        return json!({"url": base_url, "reachable": false, "error": "client_init_failed"});
    };
    let started = Instant::now();
    match client.get(&url).send().await {
        Ok(resp) => {
            let status = resp.status().as_u16();
            json!({
                "url": base_url,
                "reachable": resp.status().is_success(),
                "status_code": status,
                "latency_ms": started.elapsed().as_millis() as u64,
            })
        }
        Err(err) => json!({
            "url": base_url,
            "reachable": false,
            "latency_ms": started.elapsed().as_millis() as u64,
            "error": err.to_string(),
        }),
    }
}

async fn probe_latest_version(downloads_base: &str) -> Value {
    let url = format!("{}/latest.json", downloads_base.trim_end_matches('/'));
    let Ok(client) = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(3))
        .build()
    else {
        return json!({"latest_version": Value::Null, "update_available": false});
    };
    if let Ok(resp) = client.get(&url).send().await {
        if resp.status().is_success() {
            if let Ok(body) = resp.json::<Value>().await {
                if let Some(latest) = body.get("version").and_then(Value::as_str) {
                    return json!({
                        "latest_version": latest,
                        "update_available": latest != env!("CARGO_PKG_VERSION"),
                    });
                }
            }
        }
    }
    json!({"latest_version": Value::Null, "update_available": false})
}
