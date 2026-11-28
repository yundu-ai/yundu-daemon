//! 出站 WebSocket 长连接、15 秒心跳、指数退避重连与控制面消息路由。

pub mod protocol;

use crate::{
    adapters::probe_installed_tools,
    auth::{AgentKeyEntry, DataDir, Vault},
    proxy::LoopbackProxy,
    supervisor::RunSupervisor,
};
use anyhow::{bail, Result};
use futures_util::{SinkExt, StreamExt};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};
use tokio_tungstenite::tungstenite::{client::IntoClientRequest, Message};
use uuid::Uuid;

pub use protocol::{DaemonToServerMsg, DispatchRunPayload, ServerToDaemonMsg};

pub struct WsConfig {
    pub server_url: String,
    pub workspace_id: Uuid,
    pub device_token: String,
    pub max_concurrent_runs: usize,
    pub heartbeat_interval: Duration,
}

pub fn ws_endpoint_from_server(server_url: &str) -> String {
    let trimmed = server_url.trim_end_matches('/');
    let ws = if let Some(rest) = trimmed.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if let Some(rest) = trimmed.strip_prefix("http://") {
        format!("ws://{rest}")
    } else {
        trimmed.to_owned()
    };
    format!("{ws}/api/agents/daemon/ws")
}

/// 运行守护进程主循环（自动指数退避重连与断线续传），收到 `shutdown` 信号优雅退出。
pub async fn run_daemon_loop(
    data_dir: DataDir,
    cfg: WsConfig,
    mut shutdown: oneshot::Receiver<()>,
) -> Result<()> {
    let proxy = LoopbackProxy::start().await?;
    let machine_id = Vault::new(&data_dir).ensure_machine_id()?;
    let hostname = std::env::var("HOSTNAME")
        .or_else(|_| std::env::var("COMPUTERNAME"))
        .unwrap_or_else(|_| "local-machine".into());
    let os_arch = format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH);
    let cli_version = env!("CARGO_PKG_VERSION").to_owned();

    let supervisor = RunSupervisor::new(data_dir, proxy, cfg.max_concurrent_runs);
    let ws_url = ws_endpoint_from_server(&cfg.server_url);
    let mut backoff_ms = 250u64;

    loop {
        if shutdown.try_recv().is_ok() {
            break;
        }
        let mut req = match ws_url.clone().into_client_request() {
            Ok(r) => r,
            Err(err) => bail!("无效的服务端 WebSocket 地址: {err}"),
        };
        req.headers_mut().insert(
            "authorization",
            format!("Bearer {}", cfg.device_token).parse()?,
        );

        match tokio_tungstenite::connect_async(req).await {
            Ok((ws_stream, _)) => {
                backoff_ms = 250;
                let (mut ws_tx, mut ws_rx) = ws_stream.split();
                let (out_tx, mut out_rx) = mpsc::unbounded_channel::<DaemonToServerMsg>();

                let _ = out_tx.send(DaemonToServerMsg::Register {
                    workspace_id: cfg.workspace_id,
                    machine_id: machine_id.clone(),
                    hostname: hostname.clone(),
                    os_arch: os_arch.clone(),
                    cli_version: cli_version.clone(),
                    tools: probe_installed_tools(),
                    max_concurrent_runs: Some(cfg.max_concurrent_runs as i32),
                });

                let writer = tokio::spawn(async move {
                    while let Some(msg) = out_rx.recv().await {
                        if let Ok(text) = serde_json::to_string(&msg) {
                            if ws_tx.send(Message::Text(text.into())).await.is_err() {
                                break;
                            }
                        }
                    }
                });

                let mut hb = tokio::time::interval(cfg.heartbeat_interval);
                hb.tick().await;

                loop {
                    tokio::select! {
                        _ = &mut shutdown => {
                            supervisor.detach_sender().await;
                            drop(out_tx);
                            let _ = writer.await;
                            return Ok(());
                        }
                        _ = hb.tick() => {
                            let active_ids = supervisor.active_run_ids().await;
                            let _ = out_tx.send(DaemonToServerMsg::Heartbeat {
                                tools: Some(probe_installed_tools()),
                                active_run_ids: active_ids,
                            });
                        }
                        frame = ws_rx.next() => {
                            let Some(Ok(frame)) = frame else { break };
                            if let Message::Text(text) = frame {
                                if let Ok(msg) = serde_json::from_str::<ServerToDaemonMsg>(&text) {
                                    match msg {
                                        ServerToDaemonMsg::Registered { .. } => {
                                            supervisor.attach_sender(out_tx.clone()).await;
                                        }
                                        ServerToDaemonMsg::Pong { .. } => {}
                                        ServerToDaemonMsg::DeliverKey { agent_id, api_key, base_url } => {
                                            let vault_store = Vault::new(supervisor.data_dir());
                                            if let Ok(mut vault) = vault_store.load() {
                                                vault.agent_keys.insert(agent_id, AgentKeyEntry { api_key, base_url });
                                                if vault_store.save(&vault).is_ok() {
                                                    let _ = out_tx.send(DaemonToServerMsg::KeyAck { agent_id });
                                                }
                                            }
                                        }
                                        ServerToDaemonMsg::CancelRun { run_id, reason } => {
                                            supervisor.cancel_run(run_id, reason).await;
                                        }
                                        ServerToDaemonMsg::DispatchRun(payload) => {
                                            supervisor.spawn_run(*payload);
                                        }
                                        ServerToDaemonMsg::Error { message } => {
                                            tracing::warn!(%message, "控制面返回错误");
                                        }
                                    }
                                }
                            } else if matches!(frame, Message::Close(_)) {
                                break;
                            }
                        }
                    }
                }
                supervisor.detach_sender().await;
                drop(out_tx);
                let _ = writer.await;
            }
            Err(err) => {
                tracing::warn!(error = %err, backoff_ms, "连接控制面失败，等待退避重连");
            }
        }

        tokio::select! {
            _ = &mut shutdown => break,
            _ = tokio::time::sleep(Duration::from_millis(backoff_ms)) => {}
        }
        backoff_ms = (backoff_ms * 2).min(30_000);
    }

    Ok(())
}
