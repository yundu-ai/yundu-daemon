//! `yundu repo add|list|resolve|remove` 命令实现（支持默认当前目录、自动推断 slug 与 `--dry-run`）。

use super::{
    error::{CliError, CliResult},
    output::Output,
    RepoAction,
};
use crate::{
    auth::DataDir,
    workspace::{infer_slug_from_git, RepoStore},
};
use serde_json::json;
use std::path::PathBuf;

pub fn handle(dir: &DataDir, action: RepoAction, out: Output) -> CliResult {
    let store = RepoStore::new(dir);
    match action {
        RepoAction::Add {
            path,
            slug,
            dry_run,
        } => {
            let target_path = path.unwrap_or_else(|| PathBuf::from("."));
            let canonical_probe = std::fs::canonicalize(&target_path).map_err(|_| {
                CliError::invalid(
                    format!("路径不存在: {}", target_path.display()),
                    Some("请传入有效的本机 Git 仓库目录"),
                )
            })?;
            let resolved_slug = match slug {
                Some(s) => s,
                None => infer_slug_from_git(&canonical_probe).ok_or_else(|| {
                    CliError::invalid(
                        format!(
                            "无法从 {} 的 git origin 自动推断仓库标识",
                            canonical_probe.display()
                        ),
                        Some("请显式传入 `--slug <org/repo>`，例如：yundu repo add . --slug yundu-ai/demo"),
                    )
                })?,
            };
            let (clean_slug, canonical) = store
                .validate_registration(&resolved_slug, &canonical_probe)
                .map_err(|e| CliError::invalid(e.to_string(), None))?;

            if !dry_run {
                store.register(&clean_slug, &canonical)?;
            }

            if out.json {
                out.print_json(&json!({
                    "dry_run": dry_run,
                    "slug": clean_slug,
                    "path": canonical.display().to_string(),
                }));
            } else if dry_run {
                println!(
                    "[dry-run] 将登记本机仓库白名单：{clean_slug} -> {}",
                    canonical.display()
                );
            } else {
                println!(
                    "已登记本机仓库白名单：{clean_slug} -> {}",
                    canonical.display()
                );
            }
            Ok(())
        }
        RepoAction::List => {
            let reg = store.load()?;
            let items: Vec<_> = reg
                .repos
                .iter()
                .map(|(slug, path)| {
                    json!({
                        "slug": slug,
                        "path": path.display().to_string(),
                        "exists": path.join(".git").exists(),
                    })
                })
                .collect();
            if out.json {
                out.print_json(&json!({ "repos": items }));
            } else if reg.repos.is_empty() {
                println!("尚未登记任何本机 Git 仓库。");
                println!("提示：在项目目录中执行 `yundu repo add` 即可登记白名单。");
            } else {
                for (slug, path) in &reg.repos {
                    let status = if path.join(".git").exists() {
                        out.style_ok("ok")
                    } else {
                        out.style_warn("missing")
                    };
                    println!("{slug}\t{}\t[{status}]", path.display());
                }
            }
            Ok(())
        }
        RepoAction::Resolve { target } => {
            let resolved = store.resolve_target(&target).map_err(|e| {
                CliError::not_found(e.to_string(), Some("运行 `yundu repo list` 查看已登记仓库"))
            })?;
            if out.json {
                out.print_json(&resolved);
            } else {
                println!("slug: {}", resolved.slug.as_deref().unwrap_or("<unknown>"));
                println!("path: {}", resolved.path);
                println!(
                    "default_branch: {}",
                    resolved.default_branch.as_deref().unwrap_or("<unknown>")
                );
                println!("allowed: {}", resolved.allowed);
            }
            Ok(())
        }
        RepoAction::Remove { slug, dry_run } => {
            let mut reg = store.load()?;
            let key = slug.trim().to_owned();
            let Some(removed_path) = reg.repos.get(&key).cloned() else {
                return Err(CliError::not_found(
                    format!("白名单中未找到仓库: {key}"),
                    Some("运行 `yundu repo list` 查看已登记的仓库标识"),
                ));
            };
            if !dry_run {
                reg.repos.remove(&key);
                store.save(&reg)?;
            }
            if out.json {
                out.print_json(&json!({
                    "dry_run": dry_run,
                    "removed": true,
                    "slug": key,
                    "path": removed_path.display().to_string(),
                }));
            } else if dry_run {
                println!(
                    "[dry-run] 将从白名单移除仓库：{key} ({})",
                    removed_path.display()
                );
            } else {
                println!("已从白名单移除仓库：{key}");
            }
            Ok(())
        }
    }
}
