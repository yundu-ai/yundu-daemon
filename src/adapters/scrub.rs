//! 本机日志上报前凭据脱敏扫描（拦截 `sk-`/`yda_`/`ydi_`/`ydlocal_` 密钥串）。

const SECRET_PREFIXES: &[&str] = &["sk-", "yda_", "ydi_", "ydlocal_"];

pub fn scrub_secrets(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let rest = &input[i..];
        let matched_prefix = SECRET_PREFIXES
            .iter()
            .copied()
            .find(|p| rest.starts_with(p));
        if let Some(prefix) = matched_prefix {
            let boundary_ok = i == 0 || !bytes[i - 1].is_ascii_alphanumeric();
            if boundary_ok {
                let mut end = i + prefix.len();
                while end < bytes.len()
                    && (bytes[end].is_ascii_alphanumeric() || matches!(bytes[end], b'_' | b'-'))
                {
                    end += 1;
                }
                if end - (i + prefix.len()) >= 8 {
                    out.push_str("[REDACTED]");
                    i = end;
                    continue;
                }
            }
        }
        let ch = rest.chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::scrub_secrets;

    #[test]
    fn redacts_api_keys_device_tokens_and_local_proxy_tokens() {
        let raw = "env ANTHROPIC_API_KEY=sk-abcd1234EFGH5678 token=yda_99887766aabb local=ydlocal_1234567890 ok=sk-short";
        let cleaned = scrub_secrets(raw);
        assert!(!cleaned.contains("sk-abcd1234EFGH5678"));
        assert!(!cleaned.contains("yda_99887766aabb"));
        assert!(!cleaned.contains("ydlocal_1234567890"));
        assert!(cleaned.contains("[REDACTED]"));
        assert!(cleaned.contains("ok=sk-short"));
    }
}
