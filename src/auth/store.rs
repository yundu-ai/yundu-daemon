//! 本机状态目录布局与私密文件写入工具。

use anyhow::{Context, Result};
use serde::Serialize;
use std::{
    fs,
    path::{Path, PathBuf},
};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize)]
pub struct DiskUsageBreakdown {
    pub home_dir: String,
    pub total_bytes: u64,
    pub runs_bytes: u64,
    pub worktrees_bytes: u64,
    pub daemon_log_bytes: u64,
}

pub struct DataDir {
    root: PathBuf,
}

impl DataDir {
    pub fn open(override_dir: Option<PathBuf>) -> Result<Self> {
        let root = match override_dir {
            Some(dir) => dir,
            None => {
                if let Ok(env_dir) = std::env::var("YUNDU_DAEMON_HOME") {
                    let trimmed = env_dir.trim();
                    if !trimmed.is_empty() {
                        PathBuf::from(trimmed)
                    } else {
                        default_home_dir()?
                    }
                } else {
                    default_home_dir()?
                }
            }
        };
        fs::create_dir_all(&root)?;
        fs::create_dir_all(root.join("runs"))?;
        fs::create_dir_all(root.join("worktrees"))?;
        Ok(Self { root })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn config_path(&self) -> PathBuf {
        self.root.join("config.toml")
    }

    pub fn runs_dir(&self) -> PathBuf {
        self.root.join("runs")
    }

    pub fn worktrees_dir(&self) -> PathBuf {
        self.root.join("worktrees")
    }

    pub fn run_log_path(&self, run_id: Uuid) -> PathBuf {
        let dir = self.root.join("runs").join(run_id.to_string());
        let _ = fs::create_dir_all(&dir);
        dir.join("raw.log")
    }

    pub fn existing_run_log_path(&self, run_id: Uuid) -> PathBuf {
        self.root
            .join("runs")
            .join(run_id.to_string())
            .join("raw.log")
    }

    pub fn daemon_log_path(&self) -> PathBuf {
        self.root.join("daemon.log")
    }

    pub fn pid_path(&self) -> PathBuf {
        self.root.join("daemon.pid")
    }

    pub fn key_path(&self) -> PathBuf {
        self.root.join(".vault.key")
    }

    pub fn vault_path(&self) -> PathBuf {
        self.root.join("vault.enc")
    }

    pub fn repos_path(&self) -> PathBuf {
        self.root.join("repos.json")
    }

    pub fn disk_usage_bytes(&self) -> u64 {
        dir_size(&self.root)
    }

    pub fn disk_usage_breakdown(&self) -> DiskUsageBreakdown {
        let daemon_log_bytes = fs::metadata(self.daemon_log_path())
            .map(|m| m.len())
            .unwrap_or(0);
        DiskUsageBreakdown {
            home_dir: self.root.display().to_string(),
            total_bytes: dir_size(&self.root),
            runs_bytes: dir_size(&self.runs_dir()),
            worktrees_bytes: dir_size(&self.worktrees_dir()),
            daemon_log_bytes,
        }
    }
}

fn default_home_dir() -> Result<PathBuf> {
    let home = std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .context("无法定位用户主目录，请通过 --home 或 YUNDU_DAEMON_HOME 指定")?;
    Ok(PathBuf::from(home).join(".yundu-daemon"))
}

pub fn write_private_file(path: &Path, bytes: &[u8]) -> Result<()> {
    fs::write(path, bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

fn dir_size(path: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(path) else {
        return 0;
    };
    let mut total = 0u64;
    for entry in entries.flatten() {
        let p = entry.path();
        if let Ok(meta) = entry.metadata() {
            if meta.is_dir() {
                total = total.saturating_add(dir_size(&p));
            } else {
                total = total.saturating_add(meta.len());
            }
        }
    }
    total
}
