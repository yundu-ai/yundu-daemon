# yundu (`yundu-ai/yundu-daemon`)

> 开源跨平台命令行工具与本机运行节点守护进程，服务于 **[云渡 Agent 协作台（agents.yunduapi.dev）](https://agents.yunduapi.dev)**。  
> Open-source cross-platform CLI and local runtime daemon for **[Yundu Agents (agents.yunduapi.dev)](https://agents.yunduapi.dev)**.

主命令为短名 **`yundu`**（同时提供兼容软链 `yundu-daemon`）。CLI 遵循 `clig.dev`、`NO_COLOR` 与可组合 Agent CLI 规范：默认输出人类可读文本到 `stdout`，诊断与进度写 `stderr`，全命令统一支持 `--json` 机器可读信封与确定性退出码。

---

## 安装 / Installation

### 1. Homebrew（macOS / Linux，推荐）

```bash
brew install yundu-ai/tap/yundu-daemon
# 升级
brew upgrade yundu-daemon
```

### 2. 一键安装脚本（macOS / Linux）

强制校验 `SHA256SUMS`，主源不可达时自动切换 GitHub Releases 备用源（哈希不匹配立即中止）：

```bash
curl -fsSL https://agents.yunduapi.dev/install.sh | sh
```

也可直接从本仓库获取同等脚本：

```bash
curl -fsSL https://raw.githubusercontent.com/yundu-ai/yundu-daemon/main/scripts/install.sh | sh
```

### 3. Windows PowerShell

```powershell
irm https://agents.yunduapi.dev/install.ps1 | iex
```

### 4. 从源码安装（Rust ≥ 1.85）

```bash
cargo install --locked --git https://github.com/yundu-ai/yundu-daemon.git
```

本地克隆安装至 `~/.local/bin`：

```bash
git clone https://github.com/yundu-ai/yundu-daemon.git
cd yundu-daemon
make install-local
```

---

## 快速上手 / Quickstart

```bash
yundu doctor --offline                 # 检查本地环境与缺失项
yundu auth login                       # 通过浏览器设备码完成本机节点授权
yundu repo add .                       # 登记当前 Git 仓库（自动从 origin 推断 slug）
yundu config set workspace_id <UUID>   # 配置默认工作区
yundu daemon start                     # 后台启动运行节点守护进程
yundu daemon logs -f                   # 实时查看守护进程日志
```

---

## 命令总览 / Command Reference

### 全局选项（适用于全部子命令，位置无关）

| 选项 | 说明 |
| --- | --- |
| `--json` | 以稳定 JSON 信封输出到 `stdout` |
| `-q, --quiet` | 抑制非必要的 `stderr` 诊断输出 |
| `-v, --verbose` | 提高 `stderr` 诊断日志等级（`-v` debug / `-vv` trace） |
| `--no-input` | 非交互模式，禁用提示与自动拉起浏览器（CI / Agent 推荐） |
| `--no-color` | 禁用 ANSI 颜色（亦自动响应 `NO_COLOR` 环境变量及非 TTY） |
| `--home <DIR>` | 覆盖本机数据目录（等价 `YUNDU_DAEMON_HOME`，默认 `~/.yundu-daemon`） |

### 子命令

| 命令 | 说明 |
| --- | --- |
| `yundu doctor [--offline]` | 全链路体检：Git、凭据来源、配置、守护进程存活、`/healthz` 连通性与下一步修复建议 |
| `yundu status` | 综合查看守护进程运行态、登录状态、仓库数与已探测本地 CLI |
| `yundu auth login [--server URL] [--workspace UUID] [--no-browser]` | 浏览器设备码授权（另提供兼容快捷入口 `yundu login`） |
| `yundu auth logout [--dry-run]` | 清除本地加密保险箱中的设备令牌 |
| `yundu auth status` | 查看认证状态、凭据来源（`env`/`keychain`/`vault_file`/`missing`）与脱敏前缀 |
| `yundu daemon start [--foreground] [--server URL] [--workspace UUID] [--max-concurrent N]` | 启动守护进程（防重复拉起，前台支持 `Ctrl+C`/`SIGTERM` 优雅退出） |
| `yundu daemon stop [--timeout 10] [--force]` | 两阶段优雅停止守护进程（先 `SIGTERM`，超时或 `--force` 再强杀） |
| `yundu daemon restart [--timeout 10]` | 优雅重启守护进程 |
| `yundu daemon status` | 查看守护进程与节点综合运行状态 |
| `yundu daemon logs [-n 100] [-f] [--run <UUID>]` | 查看守护进程日志或指定执行的完整本机原始日志 |
| `yundu daemon disk-usage` | 统计 `~/.yundu-daemon`（`runs/`、`worktrees/`、`daemon.log`）磁盘占用 |
| `yundu repo add [PATH] [--slug ORG/REPO] [--dry-run]` | 登记本机仓库白名单（默认 `.`，自动推断 `origin` slug；别名 `register`） |
| `yundu repo list` | 列出已登记的全部仓库及其本地有效性 |
| `yundu repo resolve <SLUG_OR_PATH>` | 将仓库标识或本地路径解析为规范路径、当前分支与白名单状态 |
| `yundu repo remove <SLUG> [--dry-run]` | 从白名单移除仓库 |
| `yundu config show \| set <KEY> <VALUE> \| unset <KEY> \| path` | 管理明文配置 `~/.yundu-daemon/config.toml` 并展示生效来源 |
| `yundu completions <bash\|zsh\|fish\|powershell\|elvish>` | 生成 Shell 自动补全脚本并输出到 `stdout` |

---

## 配置与环境变量优先级 / Configuration & Auth

普通配置存放在明文 `~/.yundu-daemon/config.toml`，敏感凭据（设备令牌与绑定 API Key）单独保存在系统 Keychain / `0600` 权限 AES-256-GCM 加密文件 `vault.enc` 中。

生效优先级：**CLI Flag > 环境变量 > `config.toml` > 历史 Vault 回退 > 默认值**。

| 环境变量 | 说明 |
| --- | --- |
| `YUNDU_DAEMON_HOME` | 覆盖本机数据目录（默认 `~/.yundu-daemon`） |
| `YUNDU_SERVER_URL` | 覆盖控制面地址（默认 `https://agents.yunduapi.dev`） |
| `YUNDU_WORKSPACE_ID` | 覆盖默认工作区 UUID |
| `YUNDU_DEVICE_TOKEN` | 直接提供 `yda_` 设备访问令牌（优先级高于本地保险箱） |
| `YUNDU_MAX_CONCURRENT` | 覆盖节点最大并发数（`1..=100`） |
| `YUNDU_DOWNLOADS_URL` | 覆盖更新检查基址（默认 `https://downloads.yunduapi.dev`） |
| `NO_COLOR` | 非空时禁用 ANSI 彩色输出 |

---

## JSON 输出契约与退出码 / JSON Policy & Exit Codes

所有命令在携带 `--json` 时，仅向 `stdout` 输出单一合法 JSON 信封，且绝不包含完整明文密钥：

### 成功信封（退出码 `0`）

```json
{
  "ok": true,
  "data": { ... }
}
```

### 错误信封（非零退出码）

```json
{
  "ok": false,
  "error": {
    "code": "AUTH_REQUIRED",
    "message": "尚未配置设备访问令牌",
    "hint": "请先执行 `yundu auth login` 或设置环境变量 YUNDU_DEVICE_TOKEN"
  }
}
```

### 退出码表

| 退出码 | 错误码 (`error.code`) | 含义 |
| --- | --- | --- |
| `0` | — | 成功（含空列表与无鉴权时的 `doctor` 体检） |
| `1` | `RUNTIME_ERROR` | 一般运行错误（IO / 子进程启动失败等） |
| `2` | `INVALID_INPUT` | 参数解析或输入校验错误（含非法 URL / UUID / 互斥选项） |
| `3` | `AUTH_REQUIRED` | 鉴权缺失或设备授权过期 |
| `4` | `NETWORK_ERROR` | 控制面不可达或协议响应异常 |
| `5` | `CONFLICT` / `NOT_FOUND` | 状态冲突（如重复启动守护进程）或目标资源不存在 |

### 典型 `--json` 调用示例

```bash
# 1. 环境诊断（未登录也可安全执行）
yundu --json doctor --offline

# 2. 配置查询与修改
yundu --json config show
yundu --json config set workspace_id 00000000-0000-0000-0000-000000000001

# 3. 仓库白名单预检、登记与解析
yundu --json repo add . --dry-run
yundu --json repo resolve yundu-ai/yundu-daemon

# 4. 守护进程状态与磁盘占用
yundu --json status
yundu --json daemon disk-usage
```

---

## Shell 自动补全 / Shell Completions

```bash
# zsh
yundu completions zsh > "${fpath[1]}/_yundu"

# bash
yundu completions bash > ~/.local/share/bash-completion/completions/yundu

# fish
yundu completions fish > ~/.config/fish/completions/yundu.fish
```

---

## 支持平台与本地开发 / Platforms & Development

支持 5 平台预编译二进制：`aarch64-apple-darwin`、`x86_64-apple-darwin`、`x86_64-unknown-linux-musl`、`aarch64-unknown-linux-musl`、`x86_64-pc-windows-msvc`。

```bash
make check          # 运行 fmt / clippy / 单元测试 / CLI 契约测试 / 集成测试 / 安装脚本自测
make install-local  # Release 编译并安装 yundu 与兼容别名至 ~/.local/bin
```

> **macOS Gatekeeper / Windows SmartScreen 说明**：当前 v1 预编译二进制尚未接入 Apple 公证与 Windows EV 代码签名。核对 `SHA256SUMS` 后，macOS 如遇首次拦截可执行 `xattr -d com.apple.quarantine "$(command -v yundu)"`；Windows 如遇提示可点击「更多信息 → 仍要运行」。

---

## 安全与致谢 / Security & Notices

- 安全策略与官方下载源清单：[SECURITY.md](./SECURITY.md)
- 许可证：[MIT License](./LICENSE)
- 第三方设计理念致谢：[THIRD_PARTY_NOTICES.md](./THIRD_PARTY_NOTICES.md)
