//! macOS 系统钥匙串主密钥读写辅助。

use anyhow::{bail, Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};

const KEYCHAIN_SERVICE: &str = "yundu-daemon-vault";

pub fn read_key() -> Result<[u8; 32]> {
    let output = std::process::Command::new("security")
        .args(["find-generic-password", "-s", KEYCHAIN_SERVICE, "-w"])
        .output()?;
    if !output.status.success() {
        bail!("keychain miss");
    }
    let text = String::from_utf8(output.stdout)?;
    let raw = URL_SAFE_NO_PAD.decode(text.trim())?;
    if raw.len() != 32 {
        bail!("bad keychain key len");
    }
    let mut key = [0u8; 32];
    key.copy_from_slice(&raw);
    Ok(key)
}

pub fn write_key(encoded: &str) -> Result<()> {
    let user = std::env::var("USER").unwrap_or_else(|_| "yundu".into());
    let status = std::process::Command::new("security")
        .args([
            "add-generic-password",
            "-U",
            "-a",
            &user,
            "-s",
            KEYCHAIN_SERVICE,
            "-w",
            encoded,
        ])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()?;
    if !status.success() {
        bail!("keychain write failed");
    }
    Ok(())
}
