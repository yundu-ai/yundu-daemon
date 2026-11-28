//! `yundu auth login|logout|status` 命令实现。

use super::{
    error::{CliError, CliResult},
    output::Output,
    AuthAction,
};
use crate::{
    auth::{DataDir, Vault},
    config::{ConfigOverrides, ConfigStore},
};
use serde_json::{json, Value};
use std::time::Duration;
use uuid::Uuid;

pub async fn handle(dir: &DataDir, action: AuthAction, out: Output) -> CliResult {
    match action {
        AuthAction::Login {
            server,
            workspace,
            no_browser,
        } => login(dir, server, workspace, no_browser, out).await,
        AuthAction::Logout { dry_run } => logout(dir, dry_run, out),
        AuthAction::Status => status(dir, out),
    }
}

pub async fn login(
    dir: &DataDir,
    server: Option<String>,
    workspace: Option<Uuid>,
    no_browser: bool,
    out: Output,
) -> CliResult {
    let vault_store = Vault::new(dir);
    let vault_data = vault_store.load()?;
    let cfg_store = ConfigStore::new(dir);
    let eff = cfg_store
        .resolve(
            &ConfigOverrides {
                server_url: server.clone(),
                workspace_id: workspace,
                max_concurrent_runs: None,
            },
            &vault_data,
        )
        .map_err(|e| CliError::invalid(e.to_string(), None))?;
    let base = eff.server_url.value;

    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(|e| CliError::runtime(e.to_string(), None))?;
    let start: Value = client
        .post(format!("{base}/api/agents/device-auth/start"))
        .send()
        .await
        .map_err(|e| {
            CliError::network(
                format!("连接控制面 {base} 失败: {e}"),
                Some("请检查网络或使用 `yundu config set server_url <URL>` 配置服务端地址"),
            )
        })?
        .error_for_status()
        .map_err(|e| CliError::network(format!("设备授权初始化失败: {e}"), None))?
        .json()
        .await
        .map_err(|e| CliError::network(format!("解析授权响应失败: {e}"), None))?;

    let device_code = start["device_code"]
        .as_str()
        .ok_or_else(|| CliError::network("服务端未返回 device_code", None))?;
    let user_code = start["user_code"]
        .as_str()
        .ok_or_else(|| CliError::network("服务端未返回 user_code", None))?;
    let verify_path = start["verification_path"].as_str().unwrap_or("/device");
    let verify_url = format!("{base}{verify_path}");
    let interval = start["interval_secs"].as_u64().unwrap_or(2).max(1);

    out.note("请在浏览器打开以下地址并确认本机设备授权：");
    out.note(&format!("  {verify_url}"));
    out.note(&format!("设备授权码：{user_code}"));
    if !no_browser && !out.no_input && !out.json {
        try_open_browser(&verify_url);
    }

    for _ in 0..300 {
        tokio::time::sleep(Duration::from_secs(interval)).await;
        let poll: Value = client
            .post(format!("{base}/api/agents/device-auth/poll"))
            .json(&json!({"device_code": device_code}))
            .send()
            .await
            .map_err(|e| CliError::network(format!("轮询授权状态失败: {e}"), None))?
            .json()
            .await
            .map_err(|e| CliError::network(format!("解析授权轮询响应失败: {e}"), None))?;
        match poll["status"].as_str() {
            Some("approved") => {
                let token = poll["token"]
                    .as_str()
                    .ok_or_else(|| CliError::network("授权成功响应中缺少令牌", None))?
                    .to_owned();
                let mut vault = vault_store.load()?;
                vault.device_token = Some(token);
                vault_store.save(&vault)?;

                let mut file_cfg = cfg_store.load()?;
                file_cfg.server_url = Some(base.clone());
                if let Some(ws) = workspace {
                    file_cfg.workspace_id = Some(ws);
                }
                cfg_store.save(&file_cfg)?;

                let (resolved, _) = vault_store.resolve_auth()?;
                if out.json {
                    out.print_json(&json!({
                        "authenticated": true,
                        "server_url": base,
                        "workspace_id": file_cfg.workspace_id,
                        "auth_source": resolved.source,
                        "token_prefix": resolved.token_prefix,
                    }));
                } else {
                    println!(
                        "{} 本机设备授权成功，令牌已安全加密保存在本地。",
                        out.style_ok("OK")
                    );
                    println!("下一步：运行 `yundu doctor` 检查运行环境。");
                }
                return Ok(());
            }
            Some("expired") => {
                return Err(CliError::auth(
                    "设备授权码已过期",
                    Some("请重新运行 `yundu auth login`"),
                ));
            }
            _ => continue,
        }
    }
    Err(CliError::auth(
        "等待浏览器设备授权超时",
        Some("请重新运行 `yundu auth login` 并在浏览器完成确认"),
    ))
}

pub fn logout(dir: &DataDir, dry_run: bool, out: Output) -> CliResult {
    let vault_store = Vault::new(dir);
    let mut vault = vault_store.load()?;
    let had_token = vault.device_token.is_some();
    if !dry_run && had_token {
        vault.device_token = None;
        vault_store.save(&vault)?;
    }

    if out.json {
        out.print_json(&json!({
            "dry_run": dry_run,
            "cleared": had_token,
            "vault_path": dir.vault_path().display().to_string(),
        }));
    } else if dry_run {
        println!(
            "[dry-run] {}清除本地加密保险箱中的设备令牌。",
            if had_token {
                "将"
            } else {
                "当前无令牌，无需"
            }
        );
    } else if had_token {
        println!("已清除本机保存的设备访问令牌。");
    } else {
        println!("本机未保存设备访问令牌。");
    }
    Ok(())
}

pub fn status(dir: &DataDir, out: Output) -> CliResult {
    let vault_store = Vault::new(dir);
    let (resolved, vault) = vault_store.resolve_auth()?;
    let cfg = ConfigStore::new(dir)
        .resolve(&ConfigOverrides::default(), &vault)
        .map_err(|e| CliError::invalid(e.to_string(), None))?;

    let payload = json!({
        "authenticated": resolved.token.is_some(),
        "auth_source": resolved.source,
        "token_prefix": resolved.token_prefix,
        "server_url": cfg.server_url.value,
        "workspace_id": cfg.workspace_id.value,
        "machine_id": vault.machine_id,
        "bound_agent_keys": vault.agent_keys.len(),
    });
    if out.json {
        out.print_json(&payload);
    } else {
        println!(
            "登录状态: {}",
            if resolved.token.is_some() {
                out.style_ok("已认证")
            } else {
                out.style_warn("未登录")
            }
        );
        println!("凭据来源: {:?}", resolved.source);
        if let Some(prefix) = &resolved.token_prefix {
            println!("令牌前缀: {prefix}");
        }
        println!("服务端地址: {}", cfg.server_url.value);
        if let Some(ws) = cfg.workspace_id.value {
            println!("默认工作区: {ws}");
        }
        println!("已绑定 Agent Key 数: {}", vault.agent_keys.len());
    }
    Ok(())
}

fn try_open_browser(url: &str) {
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(url).spawn();
    #[cfg(target_os = "linux")]
    let _ = std::process::Command::new("xdg-open").arg(url).spawn();
    #[cfg(target_os = "windows")]
    let _ = std::process::Command::new("cmd")
        .args(["/C", "start", "", url])
        .spawn();
}
