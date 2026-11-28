//! 人类可读配置文件（`~/.yundu-daemon/config.toml`）与严格优先级解析：
//! CLI Flag > 环境变量 > config.toml > 历史 vault 兼容项 > 默认值。

use crate::auth::{DataDir, VaultData};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use uuid::Uuid;

pub const DEFAULT_SERVER_URL: &str = "https://agents.yunduapi.dev";
pub const DEFAULT_DOWNLOADS_BASE: &str = "https://downloads.yunduapi.dev";
pub const DEFAULT_MAX_CONCURRENT_RUNS: usize = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ValueSource {
    Flag,
    Env,
    Config,
    VaultFallback,
    Default,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ConfigFile {
    pub server_url: Option<String>,
    pub workspace_id: Option<Uuid>,
    pub max_concurrent_runs: Option<usize>,
    pub downloads_base_url: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct ConfigOverrides {
    pub server_url: Option<String>,
    pub workspace_id: Option<Uuid>,
    pub max_concurrent_runs: Option<usize>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ResolvedValue<T: Serialize> {
    pub value: T,
    pub source: ValueSource,
}

#[derive(Debug, Clone, Serialize)]
pub struct EffectiveConfig {
    pub server_url: ResolvedValue<String>,
    pub workspace_id: ResolvedValue<Option<Uuid>>,
    pub max_concurrent_runs: ResolvedValue<usize>,
    pub downloads_base_url: ResolvedValue<String>,
}

pub struct ConfigStore<'a> {
    dir: &'a DataDir,
}

impl<'a> ConfigStore<'a> {
    pub fn new(dir: &'a DataDir) -> Self {
        Self { dir }
    }

    pub fn load(&self) -> Result<ConfigFile> {
        let path = self.dir.config_path();
        if !path.exists() {
            return Ok(ConfigFile::default());
        }
        let raw = fs::read_to_string(&path)
            .with_context(|| format!("读取配置文件失败: {}", path.display()))?;
        toml::from_str(&raw).with_context(|| format!("解析 TOML 配置失败: {}", path.display()))
    }

    pub fn save(&self, cfg: &ConfigFile) -> Result<()> {
        let content = toml::to_string_pretty(cfg)?;
        fs::write(self.dir.config_path(), content)?;
        Ok(())
    }

    pub fn set_key(&self, key: &str, value: &str) -> Result<ConfigFile> {
        let mut cfg = self.load()?;
        let trimmed = value.trim();
        match key {
            "server_url" => {
                validate_http_url(trimmed, "server_url")?;
                cfg.server_url = Some(trimmed.trim_end_matches('/').to_owned());
            }
            "downloads_base_url" => {
                validate_http_url(trimmed, "downloads_base_url")?;
                cfg.downloads_base_url = Some(trimmed.trim_end_matches('/').to_owned());
            }
            "workspace_id" => {
                let parsed = Uuid::parse_str(trimmed)
                    .with_context(|| format!("workspace_id 必须是合法 UUID: {trimmed}"))?;
                cfg.workspace_id = Some(parsed);
            }
            "max_concurrent_runs" => {
                let n: usize = trimmed
                    .parse()
                    .with_context(|| format!("max_concurrent_runs 必须是整数: {trimmed}"))?;
                if !(1..=100).contains(&n) {
                    bail!("max_concurrent_runs 必须在 1 到 100 之间");
                }
                cfg.max_concurrent_runs = Some(n);
            }
            _ => bail!(
                "不支持的配置项 `{key}`，可用配置项：server_url, workspace_id, max_concurrent_runs, downloads_base_url"
            ),
        }
        self.save(&cfg)?;
        Ok(cfg)
    }

    pub fn unset_key(&self, key: &str) -> Result<ConfigFile> {
        let mut cfg = self.load()?;
        match key {
            "server_url" => cfg.server_url = None,
            "workspace_id" => cfg.workspace_id = None,
            "max_concurrent_runs" => cfg.max_concurrent_runs = None,
            "downloads_base_url" => cfg.downloads_base_url = None,
            _ => bail!(
                "不支持的配置项 `{key}`，可用配置项：server_url, workspace_id, max_concurrent_runs, downloads_base_url"
            ),
        }
        self.save(&cfg)?;
        Ok(cfg)
    }

    pub fn resolve(
        &self,
        overrides: &ConfigOverrides,
        vault: &VaultData,
    ) -> Result<EffectiveConfig> {
        let file = self.load()?;

        let server_url = if let Some(v) = overrides.server_url.as_deref() {
            validate_http_url(v, "server")?;
            ResolvedValue {
                value: v.trim_end_matches('/').to_owned(),
                source: ValueSource::Flag,
            }
        } else if let Ok(v) = std::env::var("YUNDU_SERVER_URL") {
            let trimmed = v.trim();
            if !trimmed.is_empty() {
                validate_http_url(trimmed, "YUNDU_SERVER_URL")?;
                ResolvedValue {
                    value: trimmed.trim_end_matches('/').to_owned(),
                    source: ValueSource::Env,
                }
            } else {
                resolve_server_from_files(&file, vault)
            }
        } else {
            resolve_server_from_files(&file, vault)
        };

        let workspace_id = if let Some(id) = overrides.workspace_id {
            ResolvedValue {
                value: Some(id),
                source: ValueSource::Flag,
            }
        } else if let Ok(v) = std::env::var("YUNDU_WORKSPACE_ID") {
            let trimmed = v.trim();
            if !trimmed.is_empty() {
                let parsed = Uuid::parse_str(trimmed).with_context(|| {
                    format!("环境变量 YUNDU_WORKSPACE_ID 不是合法 UUID: {trimmed}")
                })?;
                ResolvedValue {
                    value: Some(parsed),
                    source: ValueSource::Env,
                }
            } else {
                resolve_workspace_from_files(&file, vault)
            }
        } else {
            resolve_workspace_from_files(&file, vault)
        };

        let max_concurrent_runs = if let Some(n) = overrides.max_concurrent_runs {
            if !(1..=100).contains(&n) {
                bail!("max-concurrent 必须在 1 到 100 之间");
            }
            ResolvedValue {
                value: n,
                source: ValueSource::Flag,
            }
        } else if let Ok(v) = std::env::var("YUNDU_MAX_CONCURRENT") {
            let trimmed = v.trim();
            if !trimmed.is_empty() {
                let n: usize = trimmed.parse().with_context(|| {
                    format!("环境变量 YUNDU_MAX_CONCURRENT 必须是整数: {trimmed}")
                })?;
                if !(1..=100).contains(&n) {
                    bail!("环境变量 YUNDU_MAX_CONCURRENT 必须在 1 到 100 之间");
                }
                ResolvedValue {
                    value: n,
                    source: ValueSource::Env,
                }
            } else {
                resolve_max_concurrent_from_file(&file)
            }
        } else {
            resolve_max_concurrent_from_file(&file)
        };

        let downloads_base_url = if let Ok(v) = std::env::var("YUNDU_DOWNLOADS_URL") {
            let trimmed = v.trim();
            if !trimmed.is_empty() {
                validate_http_url(trimmed, "YUNDU_DOWNLOADS_URL")?;
                ResolvedValue {
                    value: trimmed.trim_end_matches('/').to_owned(),
                    source: ValueSource::Env,
                }
            } else {
                resolve_downloads_from_file(&file)
            }
        } else {
            resolve_downloads_from_file(&file)
        };

        Ok(EffectiveConfig {
            server_url,
            workspace_id,
            max_concurrent_runs,
            downloads_base_url,
        })
    }
}

fn resolve_server_from_files(file: &ConfigFile, vault: &VaultData) -> ResolvedValue<String> {
    if let Some(v) = file.server_url.as_deref() {
        ResolvedValue {
            value: v.trim_end_matches('/').to_owned(),
            source: ValueSource::Config,
        }
    } else if let Some(v) = vault.server_url.as_deref() {
        ResolvedValue {
            value: v.trim_end_matches('/').to_owned(),
            source: ValueSource::VaultFallback,
        }
    } else {
        ResolvedValue {
            value: DEFAULT_SERVER_URL.to_owned(),
            source: ValueSource::Default,
        }
    }
}

fn resolve_workspace_from_files(
    file: &ConfigFile,
    vault: &VaultData,
) -> ResolvedValue<Option<Uuid>> {
    if let Some(id) = file.workspace_id {
        ResolvedValue {
            value: Some(id),
            source: ValueSource::Config,
        }
    } else if let Some(id) = vault.workspace_id {
        ResolvedValue {
            value: Some(id),
            source: ValueSource::VaultFallback,
        }
    } else {
        ResolvedValue {
            value: None,
            source: ValueSource::Default,
        }
    }
}

fn resolve_max_concurrent_from_file(file: &ConfigFile) -> ResolvedValue<usize> {
    if let Some(n) = file.max_concurrent_runs {
        ResolvedValue {
            value: n.clamp(1, 100),
            source: ValueSource::Config,
        }
    } else {
        ResolvedValue {
            value: DEFAULT_MAX_CONCURRENT_RUNS,
            source: ValueSource::Default,
        }
    }
}

fn resolve_downloads_from_file(file: &ConfigFile) -> ResolvedValue<String> {
    if let Some(v) = file.downloads_base_url.as_deref() {
        ResolvedValue {
            value: v.trim_end_matches('/').to_owned(),
            source: ValueSource::Config,
        }
    } else {
        ResolvedValue {
            value: DEFAULT_DOWNLOADS_BASE.to_owned(),
            source: ValueSource::Default,
        }
    }
}

pub fn validate_http_url(url: &str, field: &str) -> Result<()> {
    if !(url.starts_with("https://") || url.starts_with("http://")) || url.len() <= 8 {
        bail!("{field} 必须是以 http:// 或 https:// 开头的合法地址: {url}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_http_url_schemes() {
        assert!(validate_http_url("https://agents.yunduapi.dev", "server_url").is_ok());
        assert!(validate_http_url("http://127.0.0.1:8082", "server_url").is_ok());
        assert!(validate_http_url("ftp://example.com", "server_url").is_err());
        assert!(validate_http_url("not-a-url", "server_url").is_err());
    }
}
