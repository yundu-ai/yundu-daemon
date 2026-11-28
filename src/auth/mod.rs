//! 本机凭据保险箱（优先系统 Keychain，无桌面环境降级为 0600 AES-256-GCM 加密文件）与鉴权来源识别。

pub mod keychain;
pub mod store;

use aes_gcm::{
    aead::{Aead, KeyInit, Payload},
    Aes256Gcm, Key, Nonce,
};
use anyhow::{bail, Context, Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs};
use uuid::Uuid;

pub use store::{write_private_file, DataDir, DiskUsageBreakdown};

const NONCE_LEN: usize = 12;
const VAULT_AAD: &[u8] = b"yundu-daemon-vault-v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthSource {
    Env,
    Keychain,
    VaultFile,
    Missing,
}

#[derive(Debug, Clone)]
pub struct ResolvedAuth {
    pub token: Option<String>,
    pub source: AuthSource,
    pub token_prefix: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AgentKeyEntry {
    pub api_key: String,
    pub base_url: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct VaultData {
    pub server_url: Option<String>,
    pub workspace_id: Option<Uuid>,
    pub device_token: Option<String>,
    pub machine_id: Option<String>,
    #[serde(default)]
    pub agent_keys: BTreeMap<Uuid, AgentKeyEntry>,
}

pub fn mask_token_prefix(token: &str) -> String {
    let chars: Vec<char> = token.chars().collect();
    if chars.len() <= 8 {
        return "***".to_owned();
    }
    let head: String = chars[..8].iter().collect();
    format!("{head}...")
}

pub struct Vault<'a> {
    dir: &'a DataDir,
}

impl<'a> Vault<'a> {
    pub fn new(dir: &'a DataDir) -> Self {
        Self { dir }
    }

    fn keychain_allowed(&self) -> bool {
        cfg!(target_os = "macos")
            && std::env::var_os("YUNDU_DAEMON_HOME").is_none()
            && std::env::var_os("YUNDU_DAEMON_NO_KEYCHAIN").is_none()
            && self
                .dir
                .root()
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n == ".yundu-daemon")
    }

    fn load_or_create_master_key(&self) -> Result<([u8; 32], bool)> {
        let use_keychain = self.keychain_allowed();
        if use_keychain {
            if let Ok(key) = keychain::read_key() {
                return Ok((key, true));
            }
        }

        let kp = self.dir.key_path();
        if kp.exists() {
            let encoded = fs::read_to_string(&kp)?;
            let raw = URL_SAFE_NO_PAD
                .decode(encoded.trim())
                .context("损坏的本机密钥文件")?;
            if raw.len() == 32 {
                let mut key = [0u8; 32];
                key.copy_from_slice(&raw);
                return Ok((key, false));
            }
        }

        let mut key = [0u8; 32];
        rand::rngs::OsRng.fill_bytes(&mut key);
        let encoded = URL_SAFE_NO_PAD.encode(key);
        if use_keychain && keychain::write_key(&encoded).is_ok() {
            return Ok((key, true));
        }
        write_private_file(&kp, encoded.as_bytes())?;
        Ok((key, false))
    }

    pub fn load_with_backend(&self) -> Result<(VaultData, bool)> {
        let vp = self.dir.vault_path();
        if !vp.exists() {
            return Ok((VaultData::default(), false));
        }
        let (key, via_keychain) = self.load_or_create_master_key()?;
        let blob = fs::read(&vp)?;
        if blob.len() <= NONCE_LEN {
            bail!("本机加密凭据文件损坏");
        }
        let (nonce, ct) = blob.split_at(NONCE_LEN);
        let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&key));
        let plain = cipher
            .decrypt(
                Nonce::from_slice(nonce),
                Payload {
                    msg: ct,
                    aad: VAULT_AAD,
                },
            )
            .map_err(|_| anyhow::anyhow!("解密本机凭据失败"))?;
        Ok((serde_json::from_slice(&plain)?, via_keychain))
    }

    pub fn load(&self) -> Result<VaultData> {
        Ok(self.load_with_backend()?.0)
    }

    pub fn save(&self, data: &VaultData) -> Result<()> {
        let (key, _) = self.load_or_create_master_key()?;
        let plain = serde_json::to_vec(data)?;
        let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&key));
        let mut nonce = [0u8; NONCE_LEN];
        rand::rngs::OsRng.fill_bytes(&mut nonce);
        let ct = cipher
            .encrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: &plain,
                    aad: VAULT_AAD,
                },
            )
            .map_err(|_| anyhow::anyhow!("加密本机凭据失败"))?;
        let mut out = Vec::with_capacity(NONCE_LEN + ct.len());
        out.extend_from_slice(&nonce);
        out.extend_from_slice(&ct);
        write_private_file(&self.dir.vault_path(), &out)
    }

    pub fn resolve_auth(&self) -> Result<(ResolvedAuth, VaultData)> {
        let (vault, via_keychain) = self.load_with_backend()?;
        if let Ok(env_tok) = std::env::var("YUNDU_DEVICE_TOKEN") {
            let trimmed = env_tok.trim();
            if !trimmed.is_empty() {
                return Ok((
                    ResolvedAuth {
                        token_prefix: Some(mask_token_prefix(trimmed)),
                        token: Some(trimmed.to_owned()),
                        source: AuthSource::Env,
                    },
                    vault,
                ));
            }
        }
        if let Some(tok) = vault
            .device_token
            .as_deref()
            .filter(|s| !s.trim().is_empty())
        {
            let source = if via_keychain {
                AuthSource::Keychain
            } else {
                AuthSource::VaultFile
            };
            return Ok((
                ResolvedAuth {
                    token_prefix: Some(mask_token_prefix(tok)),
                    token: Some(tok.to_owned()),
                    source,
                },
                vault,
            ));
        }
        Ok((
            ResolvedAuth {
                token: None,
                source: AuthSource::Missing,
                token_prefix: None,
            },
            vault,
        ))
    }

    pub fn ensure_machine_id(&self) -> Result<String> {
        let mut data = self.load()?;
        if let Some(id) = data.machine_id.clone() {
            return Ok(id);
        }
        let id = format!("m-{}", &Uuid::new_v4().simple().to_string()[..12]);
        data.machine_id = Some(id.clone());
        self.save(&data)?;
        Ok(id)
    }
}
