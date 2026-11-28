# Security Policy

## 官方下载来源 / Official Distribution Origins

请仅从以下官方来源获取 `yundu-daemon` 预编译产物与安装脚本：

1. Cloudflare R2 公开下载域：`https://downloads.yunduapi.dev`
2. GitHub Releases：`https://github.com/yundu-ai/yundu-daemon/releases`
3. Homebrew Tap：`https://github.com/yundu-ai/homebrew-tap`（`brew install yundu-ai/tap/yundu-daemon`）
4. 安装脚本：`https://agents.yunduapi.dev/install.sh` / `https://agents.yunduapi.dev/install.ps1`

## 完整性校验 / Integrity Verification

每次发版都会同步产出 `SHA256SUMS` 校验清单，安装脚本与 Homebrew Formula 均会强制验证下载归档的 SHA-256 摘要，摘要不一致时立即中止安装。手动下载用户请先使用 `shasum -a 256`、`sha256sum` 或 PowerShell `Get-FileHash` 核对摘要后再解压运行。

## 本机凭据与数据安全 / Local Credentials & Storage

- 设备访问令牌（`yda_` 前缀）与绑定的云渡 API Key 均在本地加密存储（macOS 优先使用系统 Keychain，其余环境使用受 `0600` 权限保护的 AES-256-GCM 加密文件，位于 `~/.yundu-daemon/`）。
- 可随时在 [agents.yunduapi.dev](https://agents.yunduapi.dev) 的「运行节点与代理」页面按设备吊销令牌，或在本机执行 `yundu-daemon logout`。
- 运行节点默认仅归属人私有；开启团队共享前需明确确认风险，并可启用派单审批门禁。

## 报告安全漏洞 / Reporting a Vulnerability

如发现 `yundu-daemon` 或其发布链路存在安全漏洞，请**勿**在公开 Issue 中披露细节。请通过 GitHub Security Advisories（本仓库 **Security → Advisories → Report a vulnerability**）私密提交复现步骤与影响范围，我们将在确认后尽快评估并发布修复版本。
