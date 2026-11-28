//! `yundu config show|set|unset|path` 命令实现。

use super::{
    error::{CliError, CliResult},
    output::Output,
    ConfigAction,
};
use crate::{
    auth::{DataDir, Vault},
    config::{ConfigOverrides, ConfigStore},
};
use serde_json::json;

pub fn handle(dir: &DataDir, action: ConfigAction, out: Output) -> CliResult {
    let store = ConfigStore::new(dir);
    match action {
        ConfigAction::Path => {
            let path = dir.config_path().display().to_string();
            if out.json {
                out.print_json(&json!({ "config_path": path }));
            } else {
                println!("{path}");
            }
            Ok(())
        }
        ConfigAction::Show => {
            let vault = Vault::new(dir).load()?;
            let eff = store
                .resolve(&ConfigOverrides::default(), &vault)
                .map_err(|e| CliError::invalid(e.to_string(), None))?;
            if out.json {
                out.print_json(&json!({
                    "config_path": dir.config_path().display().to_string(),
                    "effective": eff,
                }));
            } else {
                println!("配置文件: {}", dir.config_path().display());
                println!(
                    "  server_url          = {} ({:?})",
                    eff.server_url.value, eff.server_url.source
                );
                println!(
                    "  workspace_id        = {} ({:?})",
                    eff.workspace_id
                        .value
                        .map(|u| u.to_string())
                        .unwrap_or_else(|| "<unset>".into()),
                    eff.workspace_id.source
                );
                println!(
                    "  max_concurrent_runs = {} ({:?})",
                    eff.max_concurrent_runs.value, eff.max_concurrent_runs.source
                );
                println!(
                    "  downloads_base_url  = {} ({:?})",
                    eff.downloads_base_url.value, eff.downloads_base_url.source
                );
            }
            Ok(())
        }
        ConfigAction::Set { key, value } => {
            let updated = store.set_key(&key, &value).map_err(|e| {
                CliError::invalid(
                    e.to_string(),
                    Some("运行 `yundu config show` 查看支持的配置项"),
                )
            })?;
            if out.json {
                out.print_json(&json!({
                    "updated": key,
                    "config_path": dir.config_path().display().to_string(),
                    "config": updated,
                }));
            } else {
                println!("已更新配置 {key} -> {value}");
            }
            Ok(())
        }
        ConfigAction::Unset { key } => {
            let updated = store
                .unset_key(&key)
                .map_err(|e| CliError::invalid(e.to_string(), None))?;
            if out.json {
                out.print_json(&json!({
                    "unset": key,
                    "config_path": dir.config_path().display().to_string(),
                    "config": updated,
                }));
            } else {
                println!("已清除配置项 {key}（恢复默认值）。");
            }
            Ok(())
        }
    }
}
