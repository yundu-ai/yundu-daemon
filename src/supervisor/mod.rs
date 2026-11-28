//! 本机并发执行监督器：并发池限流、单次时长/消费熔断、断线事件缓冲与子进程树清理。

use crate::{
    adapters::{kill_process_tree, resolve_adapter, scrub_secrets, AdapterInvocation},
    auth::{DataDir, Vault},
    proxy::LoopbackProxy,
    workspace::{
        collect_diff_summary, extract_pr_url, prepare_isolated_workspace, RepoStore, WorkspaceSpec,
    },
    ws::protocol::{DaemonToServerMsg, DispatchRunPayload},
};
use std::{
    collections::{HashMap, VecDeque},
    fs::OpenOptions,
    io::Write,
    sync::Arc,
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    sync::{mpsc, oneshot, Mutex, Semaphore},
};
use uuid::Uuid;

pub struct RunSupervisor {
    data_dir: DataDir,
    proxy: LoopbackProxy,
    semaphore: Arc<Semaphore>,
    cancels: Mutex<HashMap<Uuid, oneshot::Sender<String>>>,
    outbox: Mutex<VecDeque<DaemonToServerMsg>>,
    live_tx: Mutex<Option<mpsc::UnboundedSender<DaemonToServerMsg>>>,
}

impl RunSupervisor {
    pub fn new(data_dir: DataDir, proxy: LoopbackProxy, max_concurrent_runs: usize) -> Arc<Self> {
        Arc::new(Self {
            data_dir,
            proxy,
            semaphore: Arc::new(Semaphore::new(max_concurrent_runs.clamp(1, 100))),
            cancels: Mutex::new(HashMap::new()),
            outbox: Mutex::new(VecDeque::new()),
            live_tx: Mutex::new(None),
        })
    }

    pub fn data_dir(&self) -> &DataDir {
        &self.data_dir
    }

    pub async fn attach_sender(&self, tx: mpsc::UnboundedSender<DaemonToServerMsg>) {
        *self.live_tx.lock().await = Some(tx.clone());
        let mut q = self.outbox.lock().await;
        while let Some(msg) = q.pop_front() {
            if tx.send(msg).is_err() {
                break;
            }
        }
    }

    pub async fn detach_sender(&self) {
        *self.live_tx.lock().await = None;
    }

    pub async fn active_run_ids(&self) -> Vec<Uuid> {
        self.cancels.lock().await.keys().copied().collect()
    }

    pub async fn cancel_run(&self, run_id: Uuid, reason: String) {
        if let Some(cancel_tx) = self.cancels.lock().await.remove(&run_id) {
            let _ = cancel_tx.send(reason);
        }
    }

    pub fn spawn_run(self: &Arc<Self>, payload: DispatchRunPayload) {
        let sup = self.clone();
        tokio::spawn(async move {
            sup.execute_run(payload).await;
        });
    }

    async fn send_or_buffer(&self, msg: DaemonToServerMsg) {
        let tx = self.live_tx.lock().await.clone();
        if let Some(sender) = tx {
            if sender.send(msg.clone()).is_ok() {
                return;
            }
        }
        let mut q = self.outbox.lock().await;
        if q.len() >= 2000 {
            q.pop_front();
        }
        q.push_back(msg);
    }

    async fn fail_run(&self, run_id: Uuid, reason: String, estimated_cost_micro: Option<i64>) {
        self.cancels.lock().await.remove(&run_id);
        self.send_or_buffer(DaemonToServerMsg::RunFailed {
            run_id,
            reason,
            estimated_cost_micro,
        })
        .await;
    }

    async fn execute_run(&self, payload: DispatchRunPayload) {
        let _permit = match self.semaphore.clone().acquire_owned().await {
            Ok(p) => p,
            Err(_) => return,
        };

        let (cancel_tx, mut cancel_rx) = oneshot::channel::<String>();
        self.cancels.lock().await.insert(payload.run_id, cancel_tx);

        let Some(adapter) = resolve_adapter(&payload.adapter_kind) else {
            self.fail_run(
                payload.run_id,
                format!("不支持的 CLI 适配器: {}", payload.adapter_kind),
                None,
            )
            .await;
            return;
        };

        let repo_slug = payload.repo_slug.as_deref().unwrap_or("");
        let source_repo = match RepoStore::new(&self.data_dir).resolve_allowed(repo_slug) {
            Ok(p) => p,
            Err(err) => {
                self.fail_run(payload.run_id, scrub_secrets(&err.to_string()), None)
                    .await;
                return;
            }
        };

        let prepared = match prepare_isolated_workspace(&WorkspaceSpec {
            source_repo: &source_repo,
            worktrees_root: &self.data_dir.worktrees_dir(),
            issue_id: payload.issue_id,
            issue_key: &payload.issue_key,
            run_id: payload.run_id,
            default_branch: &payload.default_branch,
            base_branch: payload.base_branch.as_deref(),
            adapter_kind: &payload.adapter_kind,
        }) {
            Ok(w) => w,
            Err(err) => {
                self.fail_run(payload.run_id, scrub_secrets(&err.to_string()), None)
                    .await;
                return;
            }
        };

        let mut proxy_creds: Option<(String, String)> = None;
        if payload.billing_mode == "yundu_key" {
            let vault = Vault::new(&self.data_dir).load().ok();
            let Some(key_entry) = vault.and_then(|v| v.agent_keys.get(&payload.agent_id).cloned())
            else {
                self.fail_run(
                    payload.run_id,
                    "未在本机找到该 Agent 绑定的云渡 API Key，请先在网页端重新绑定".into(),
                    None,
                )
                .await;
                return;
            };
            proxy_creds = Some(
                self.proxy
                    .register_run(payload.run_id, key_entry.api_key, key_entry.base_url)
                    .await,
            );
        }

        self.send_or_buffer(DaemonToServerMsg::RunStarted {
            run_id: payload.run_id,
            branch_name: Some(prepared.branch_name.clone()),
        })
        .await;

        let mut full_prompt = format!(
            "[{}] {}\n\n{}",
            payload.issue_key, payload.title, payload.description
        );
        if !payload.prompt_context.trim().is_empty() {
            full_prompt.push_str("\n\n补充上下文:\n");
            full_prompt.push_str(payload.prompt_context.trim());
        }

        let mut cmd = adapter.build_command(&AdapterInvocation {
            workdir: &prepared.workdir,
            prompt: &full_prompt,
            model: payload.model.as_deref(),
            proxy_base_url: proxy_creds.as_ref().map(|(u, _)| u.as_str()),
            proxy_local_token: proxy_creds.as_ref().map(|(_, t)| t.as_str()),
        });
        cmd.stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());

        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(err) => {
                if proxy_creds.is_some() {
                    self.proxy.unregister_run(payload.run_id).await;
                }
                self.fail_run(payload.run_id, format!("启动本地 CLI 失败: {err}"), None)
                    .await;
                return;
            }
        };

        let pid = child.id();
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let log_file_path = self.data_dir.run_log_path(payload.run_id);
        let (line_tx, mut line_rx) = mpsc::unbounded_channel::<String>();

        if let Some(out) = stdout {
            let tx = line_tx.clone();
            tokio::spawn(async move {
                let mut lines = BufReader::new(out).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    let _ = tx.send(line);
                }
            });
        }
        if let Some(err) = stderr {
            let tx = line_tx.clone();
            tokio::spawn(async move {
                let mut lines = BufReader::new(err).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    let _ = tx.send(line);
                }
            });
        }
        drop(line_tx);

        let deadline =
            tokio::time::sleep(Duration::from_secs(payload.max_duration_secs.max(1) as u64));
        tokio::pin!(deadline);

        let mut seq = 0i64;
        let mut est_cost: Option<i64> = None;
        let mut collected_output = String::new();
        let mut cancelled_reason: Option<String> = None;
        let mut timed_out = false;
        let mut budget_exceeded = false;

        loop {
            tokio::select! {
                reason = &mut cancel_rx => {
                    cancelled_reason = Some(reason.unwrap_or_else(|_| "cancelled".into()));
                    if let Some(p) = pid {
                        kill_process_tree(p);
                    }
                    let _ = child.kill().await;
                    break;
                }
                _ = &mut deadline => {
                    timed_out = true;
                    if let Some(p) = pid {
                        kill_process_tree(p);
                    }
                    let _ = child.kill().await;
                    break;
                }
                maybe_line = line_rx.recv() => {
                    let Some(raw_line) = maybe_line else { break };
                    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&log_file_path) {
                        let _ = writeln!(f, "{raw_line}");
                    }
                    let scrubbed = scrub_secrets(&raw_line);
                    if collected_output.len() < 32_768 {
                        collected_output.push_str(&scrubbed);
                        collected_output.push('\n');
                    }
                    let norm = adapter.normalize_line(&scrubbed);
                    if let Some(c) = norm.estimated_cost_micro {
                        est_cost = Some(c);
                        if let Some(cap) = payload.daily_budget_micro {
                            if c > cap {
                                budget_exceeded = true;
                                if let Some(p) = pid {
                                    kill_process_tree(p);
                                }
                                let _ = child.kill().await;
                                break;
                            }
                        }
                    }
                    seq += 1;
                    self.send_or_buffer(DaemonToServerMsg::RunEvent {
                        run_id: payload.run_id,
                        seq,
                        kind: norm.kind.to_owned(),
                        payload: norm.payload,
                    })
                    .await;
                }
            }
        }

        let exit_status = child.wait().await.ok();
        if proxy_creds.is_some() {
            self.proxy.unregister_run(payload.run_id).await;
        }
        self.cancels.lock().await.remove(&payload.run_id);

        if cancelled_reason.is_some() {
            self.send_or_buffer(DaemonToServerMsg::RunCancelled {
                run_id: payload.run_id,
            })
            .await;
        } else if timed_out {
            self.send_or_buffer(DaemonToServerMsg::RunFailed {
                run_id: payload.run_id,
                reason: "execution_timeout".into(),
                estimated_cost_micro: est_cost,
            })
            .await;
        } else if budget_exceeded {
            self.send_or_buffer(DaemonToServerMsg::RunFailed {
                run_id: payload.run_id,
                reason: "budget_limit_exceeded".into(),
                estimated_cost_micro: est_cost,
            })
            .await;
        } else if exit_status.is_some_and(|s| s.success()) {
            let diff_summary = collect_diff_summary(&prepared.workdir, &payload.default_branch);
            let pr_url = extract_pr_url(&collected_output);
            self.send_or_buffer(DaemonToServerMsg::RunCompleted {
                run_id: payload.run_id,
                branch_name: Some(prepared.branch_name),
                pr_url,
                diff_summary: Some(diff_summary),
                estimated_cost_micro: est_cost,
                summary_comment: None,
            })
            .await;
        } else {
            let code = exit_status.and_then(|s| s.code()).unwrap_or(-1);
            self.send_or_buffer(DaemonToServerMsg::RunFailed {
                run_id: payload.run_id,
                reason: format!("cli_exit_{code}"),
                estimated_cost_micro: est_cost,
            })
            .await;
        }
    }
}
