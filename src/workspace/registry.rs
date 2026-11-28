//! 本机 Git 仓库白名单持久化、路径越权防护与自动 slug 推断。

use crate::auth::{write_private_file, DataDir};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RepoRegistry {
    pub repos: BTreeMap<String, PathBuf>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ResolvedRepo {
    pub slug: Option<String>,
    pub path: String,
    pub default_branch: Option<String>,
    pub allowed: bool,
    pub exists: bool,
}

pub struct RepoStore<'a> {
    dir: &'a DataDir,
}

impl<'a> RepoStore<'a> {
    pub fn new(dir: &'a DataDir) -> Self {
        Self { dir }
    }

    pub fn load(&self) -> Result<RepoRegistry> {
        let path = self.dir.repos_path();
        if !path.exists() {
            return Ok(RepoRegistry::default());
        }
        Ok(serde_json::from_slice(&fs::read(&path)?)?)
    }

    pub fn save(&self, reg: &RepoRegistry) -> Result<()> {
        write_private_file(&self.dir.repos_path(), &serde_json::to_vec_pretty(reg)?)
    }

    pub fn validate_registration(&self, slug: &str, path: &Path) -> Result<(String, PathBuf)> {
        let slug = slug.trim();
        if slug.is_empty()
            || slug.contains("..")
            || slug.starts_with('/')
            || slug.chars().any(char::is_control)
        {
            bail!("仓库标识无效: `{slug}`");
        }
        let canonical =
            fs::canonicalize(path).with_context(|| format!("路径不存在: {}", path.display()))?;
        if !canonical.join(".git").exists() {
            bail!("目标路径不是有效的 Git 仓库目录: {}", canonical.display());
        }
        Ok((slug.to_owned(), canonical))
    }

    pub fn register(&self, slug: &str, path: &Path) -> Result<PathBuf> {
        let (clean_slug, canonical) = self.validate_registration(slug, path)?;
        let mut reg = self.load()?;
        reg.repos.insert(clean_slug, canonical.clone());
        self.save(&reg)?;
        Ok(canonical)
    }

    pub fn resolve_allowed(&self, slug: &str) -> Result<PathBuf> {
        let slug = slug.trim();
        if slug.is_empty() || slug.contains("..") || slug.starts_with('/') {
            bail!("拒绝非法的仓库路径或越权标识: {slug}");
        }
        let reg = self.load()?;
        let Some(path) = reg.repos.get(slug) else {
            bail!("仓库 `{slug}` 不在本机白名单中，请先执行 `yundu repo add` 登记");
        };
        let canonical = fs::canonicalize(path)?;
        if !canonical.join(".git").exists() {
            bail!("白名单路径不再是有效 Git 仓库: {}", canonical.display());
        }
        Ok(canonical)
    }

    /// 解析人类输入的仓库 slug 或本地路径，返回规范路径、分支及是否已在白名单中。
    pub fn resolve_target(&self, query: &str) -> Result<ResolvedRepo> {
        let trimmed = query.trim();
        let reg = self.load()?;
        if let Some(path) = reg.repos.get(trimmed) {
            let exists = path.join(".git").exists();
            let default_branch = if exists {
                detect_default_branch(path)
            } else {
                None
            };
            return Ok(ResolvedRepo {
                slug: Some(trimmed.to_owned()),
                path: path.display().to_string(),
                default_branch,
                allowed: exists,
                exists,
            });
        }

        let candidate = Path::new(trimmed);
        let canonical = fs::canonicalize(candidate)
            .with_context(|| format!("未在白名单或本机路径中找到仓库: {trimmed}"))?;
        if !canonical.join(".git").exists() {
            bail!("目标路径不是有效的 Git 仓库目录: {}", canonical.display());
        }
        let matched_slug = reg
            .repos
            .iter()
            .find(|(_, p)| fs::canonicalize(p).ok().as_ref() == Some(&canonical))
            .map(|(k, _)| k.clone());
        let allowed = matched_slug.is_some();
        let slug = matched_slug.or_else(|| infer_slug_from_git(&canonical));
        Ok(ResolvedRepo {
            slug,
            path: canonical.display().to_string(),
            default_branch: detect_default_branch(&canonical),
            allowed,
            exists: true,
        })
    }
}

/// 从 `git remote get-url origin` 推断 `org/repo` 标识（支持 SSH 与 HTTPS 常见写法）。
pub fn infer_slug_from_git(dir: &Path) -> Option<String> {
    let out = Command::new("git")
        .current_dir(dir)
        .args(["remote", "get-url", "origin"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let raw = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    parse_git_remote_slug(&raw)
}

pub fn parse_git_remote_slug(url: &str) -> Option<String> {
    let trimmed = url.trim().trim_end_matches('/');
    let trimmed = trimmed.strip_suffix(".git").unwrap_or(trimmed);
    let path_part = if let Some(rest) = trimmed.strip_prefix("https://") {
        rest.split_once('/')?.1
    } else if let Some(rest) = trimmed.strip_prefix("http://") {
        rest.split_once('/')?.1
    } else if let Some(rest) = trimmed.strip_prefix("ssh://") {
        rest.split_once('/')?.1
    } else if let Some((_, path)) = trimmed.split_once(':') {
        path
    } else {
        return None;
    };
    let clean = path_part.trim_matches('/');
    if clean.is_empty() || clean.contains("..") || !clean.contains('/') {
        return None;
    }
    Some(clean.to_owned())
}

pub fn detect_default_branch(dir: &Path) -> Option<String> {
    let out = Command::new("git")
        .current_dir(dir)
        .args(["symbolic-ref", "--short", "HEAD"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let branch = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    (!branch.is_empty()).then_some(branch)
}

#[cfg(test)]
mod tests {
    use super::parse_git_remote_slug;

    #[test]
    fn parses_common_ssh_and_https_git_remotes() {
        assert_eq!(
            parse_git_remote_slug("git@github.com:yundu-ai/yundu-daemon.git").as_deref(),
            Some("yundu-ai/yundu-daemon")
        );
        assert_eq!(
            parse_git_remote_slug("https://github.com/yundu-ai/yundu-daemon.git").as_deref(),
            Some("yundu-ai/yundu-daemon")
        );
        assert_eq!(
            parse_git_remote_slug("ssh://git@gitlab.com/team/sub/repo.git").as_deref(),
            Some("team/sub/repo")
        );
        assert_eq!(parse_git_remote_slug("not-a-remote"), None);
    }
}
