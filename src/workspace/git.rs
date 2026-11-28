//! 本机 Git worktree 隔离、Codex 沙箱独立克隆适配、Diff 统计与 PR 链接提取（严禁自动推主干或合 PR）。

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::{
    path::{Path, PathBuf},
    process::Command,
};
use uuid::Uuid;

const MAX_DIFF_PREVIEW_BYTES: usize = 8192;

pub struct PreparedWorkspace {
    pub workdir: PathBuf,
    pub branch_name: String,
}

fn run_git(cwd: &Path, args: &[&str]) -> Result<String> {
    let out = Command::new("git")
        .current_dir(cwd)
        .args(args)
        .output()
        .with_context(|| format!("执行 git {:?} 失败", args))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        bail!("git {:?} 退出失败: {}", args, stderr.trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

fn sanitize_branch_part(raw: &str) -> String {
    raw.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') {
                c
            } else {
                '-'
            }
        })
        .collect()
}

pub struct WorkspaceSpec<'a> {
    pub source_repo: &'a Path,
    pub worktrees_root: &'a Path,
    pub issue_id: Uuid,
    pub issue_key: &'a str,
    pub run_id: Uuid,
    pub default_branch: &'a str,
    pub base_branch: Option<&'a str>,
    pub adapter_kind: &'a str,
}

/// 为一次执行准备隔离工作目录与独立分支；同议题后续执行复用既有工作目录与分支。
/// 在 Linux / Windows 下对 `codex` 适配器使用独立克隆以避免沙箱只读 `.git` 指针问题。
pub fn prepare_isolated_workspace(spec: &WorkspaceSpec<'_>) -> Result<PreparedWorkspace> {
    let WorkspaceSpec {
        source_repo,
        worktrees_root,
        issue_id,
        issue_key,
        run_id,
        default_branch,
        base_branch,
        adapter_kind,
    } = *spec;
    let use_standalone_clone =
        adapter_kind == "codex" && (cfg!(target_os = "linux") || cfg!(target_os = "windows"));
    let workdir = worktrees_root.join(issue_id.to_string());
    let short_run = &run_id.simple().to_string()[..8];
    let target_branch = match base_branch.map(str::trim).filter(|s| !s.is_empty()) {
        Some(existing)
            if existing != default_branch && existing != "main" && existing != "master" =>
        {
            existing.to_owned()
        }
        _ => format!("yundu/{}-{short_run}", sanitize_branch_part(issue_key)),
    };

    if workdir.exists() {
        let has_branch = Command::new("git")
            .current_dir(&workdir)
            .args(["rev-parse", "--verify", &target_branch])
            .output()
            .is_ok_and(|o| o.status.success());
        if has_branch {
            run_git(&workdir, &["checkout", &target_branch])?;
        } else {
            run_git(&workdir, &["checkout", "-b", &target_branch])?;
        }
        return Ok(PreparedWorkspace {
            workdir,
            branch_name: target_branch,
        });
    }

    if use_standalone_clone {
        let src = source_repo.to_string_lossy().to_string();
        let dst = workdir.to_string_lossy().to_string();
        let out = Command::new("git")
            .args(["clone", "--local", &src, &dst])
            .output()
            .context("git clone --local 失败")?;
        if !out.status.success() {
            bail!(
                "创建独立克隆失败: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        let has_branch = Command::new("git")
            .current_dir(&workdir)
            .args(["rev-parse", "--verify", &target_branch])
            .output()
            .is_ok_and(|o| o.status.success());
        if has_branch {
            run_git(&workdir, &["checkout", &target_branch])?;
        } else {
            run_git(&workdir, &["checkout", "-b", &target_branch])?;
        }
        return Ok(PreparedWorkspace {
            workdir,
            branch_name: target_branch,
        });
    }

    let _ = Command::new("git")
        .current_dir(source_repo)
        .args(["worktree", "prune"])
        .output();

    let dst = workdir.to_string_lossy().to_string();
    let has_branch = Command::new("git")
        .current_dir(source_repo)
        .args(["rev-parse", "--verify", &target_branch])
        .output()
        .is_ok_and(|o| o.status.success());
    if has_branch {
        run_git(source_repo, &["worktree", "add", &dst, &target_branch])?;
    } else {
        let start_ref = if Command::new("git")
            .current_dir(source_repo)
            .args(["rev-parse", "--verify", default_branch])
            .output()
            .is_ok_and(|o| o.status.success())
        {
            default_branch
        } else {
            "HEAD"
        };
        run_git(
            source_repo,
            &["worktree", "add", "-b", &target_branch, &dst, start_ref],
        )?;
    }

    Ok(PreparedWorkspace {
        workdir,
        branch_name: target_branch,
    })
}

/// 采集当前工作区相对默认分支或未提交改动的变更摘要（文件数、增删行与截断 Diff 预览）。
pub fn collect_diff_summary(workdir: &Path, default_branch: &str) -> Value {
    let base_ref = if Command::new("git")
        .current_dir(workdir)
        .args(["rev-parse", "--verify", default_branch])
        .output()
        .is_ok_and(|o| o.status.success())
    {
        default_branch
    } else {
        "HEAD"
    };

    let numstat = run_git(workdir, &["diff", "--numstat", base_ref]).unwrap_or_default();
    let mut files = 0usize;
    let mut insertions = 0usize;
    let mut deletions = 0usize;
    for line in numstat.lines() {
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() >= 3 {
            files += 1;
            insertions += parts[0].parse::<usize>().unwrap_or(0);
            deletions += parts[1].parse::<usize>().unwrap_or(0);
        }
    }

    let status_porcelain = run_git(workdir, &["status", "--porcelain"]).unwrap_or_default();
    let untracked = status_porcelain
        .lines()
        .filter(|l| l.starts_with("?? "))
        .count();
    files += untracked;

    let raw_diff = run_git(workdir, &["diff", base_ref]).unwrap_or_default();
    let mut preview = raw_diff;
    let truncated = preview.len() > MAX_DIFF_PREVIEW_BYTES;
    if truncated {
        let mut end = MAX_DIFF_PREVIEW_BYTES;
        while !preview.is_char_boundary(end) && end > 0 {
            end -= 1;
        }
        preview.truncate(end);
    }

    json!({
        "files": files,
        "insertions": insertions,
        "deletions": deletions,
        "diff_preview": preview,
        "truncated": truncated,
    })
}

/// 从 CLI 输出（纯文本或 JSON 流）中提取可选的 PR / MR 链接（复用用户本机 `gh` / `glab` 鉴权）。
pub fn extract_pr_url(output: &str) -> Option<String> {
    for (prefix, marker) in [
        ("https://github.com/", "/pull/"),
        ("https://gitlab.com/", "/-/merge_requests/"),
    ] {
        let mut rest = output;
        while let Some(idx) = rest.find(prefix) {
            let candidate_start = &rest[idx..];
            let end = candidate_start
                .find(|c: char| {
                    c.is_whitespace() || matches!(c, '"' | '\'' | ')' | ']' | '}' | ',' | '<' | '>')
                })
                .unwrap_or(candidate_start.len());
            let url = candidate_start[..end].trim_end_matches('.');
            if url.contains(marker) {
                return Some(url.to_owned());
            }
            rest = &candidate_start[prefix.len()..];
        }
    }
    None
}
