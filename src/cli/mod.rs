//! `yundu` 顶层 CLI 契约定义（遵循 clig.dev、clap v4 与可组合 Agent CLI 规范）。

pub mod auth;
pub mod config;
pub mod daemon;
pub mod doctor;
pub mod error;
pub mod output;
pub mod repo;

use crate::auth::DataDir;
use clap::{ArgAction, Args, Parser, Subcommand};
use clap_complete::Shell;
use error::{CliError, CliResult};
use output::Output;
use std::path::PathBuf;
use uuid::Uuid;

const TOP_EXAMPLES: &str = "\
EXAMPLES:
  yundu doctor --offline                 检查本机环境与配置（不依赖网络）
  yundu --json doctor                    以 JSON 输出完整环境与服务连通性诊断
  yundu auth login                       通过浏览器设备码授权本机节点
  yundu repo add .                       登记当前 Git 仓库（自动从 origin 推断标识）
  yundu config set workspace_id <UUID>   设置默认工作区
  yundu daemon start                     在后台启动本机运行节点守护进程
  yundu daemon logs -f                   实时跟踪守护进程日志

ENVIRONMENT:
  YUNDU_DAEMON_HOME      覆盖本机数据目录（默认 ~/.yundu-daemon）
  YUNDU_SERVER_URL       覆盖控制面地址（默认 https://agents.yunduapi.dev）
  YUNDU_WORKSPACE_ID     覆盖默认工作区 UUID
  YUNDU_DEVICE_TOKEN     提供设备访问令牌（优先级高于本地加密保险箱）
  YUNDU_MAX_CONCURRENT   覆盖节点最大并发执行数（1..=100）
  NO_COLOR               非空时禁用 ANSI 彩色输出

DOCS & SUPPORT:
  https://agents.yunduapi.dev
  https://github.com/yundu-ai/yundu-daemon/issues";

#[derive(Debug, Clone, Args)]
pub struct GlobalOpts {
    /// 以稳定 JSON 信封输出到 stdout（{"ok":true,"data":...} / {"ok":false,"error":...}）
    #[arg(long, global = true)]
    pub json: bool,

    /// 静默模式：抑制非必要的 stderr 提示信息
    #[arg(short, long, global = true)]
    pub quiet: bool,

    /// 提高 stderr 诊断日志详略（可重复：-v debug, -vv trace）
    #[arg(short, long, global = true, action = ArgAction::Count)]
    pub verbose: u8,

    /// 非交互模式：禁用提示与自动拉起浏览器（适用于 CI 与自动化代理）
    #[arg(long, global = true)]
    pub no_input: bool,

    /// 禁用 ANSI 彩色输出（亦自动响应 NO_COLOR 环境变量）
    #[arg(long, global = true)]
    pub no_color: bool,

    /// 覆盖本机数据目录（默认 ~/.yundu-daemon）
    #[arg(long, global = true, env = "YUNDU_DAEMON_HOME", value_name = "DIR")]
    pub home: Option<PathBuf>,
}

#[derive(Debug, Parser)]
#[command(
    name = "yundu",
    version,
    about = "云渡 Agent 协作台本机运行节点命令行工具与守护进程",
    long_about = "将本机代码仓库与本地 Coding CLI（Claude Code / Codex）安全接入 agents.yunduapi.dev。\n所有子命令均支持全局 --json 输出与确定性退出码（0 成功 / 1 运行错误 / 2 参数错误 / 3 鉴权错误 / 4 网络错误 / 5 状态冲突或未找到）。",
    after_help = TOP_EXAMPLES,
    arg_required_else_help = true,
    propagate_version = true
)]
pub struct Cli {
    #[command(flatten)]
    pub global: GlobalOpts,

    #[command(subcommand)]
    pub command: Commands,
}

#[derive(Debug, Subcommand)]
pub enum Commands {
    /// 检查本机 Git、登录凭据来源、配置、守护进程存活与服务端连通性
    Doctor {
        /// 跳过远端 /healthz 与版本更新网络探测（离线模式）
        #[arg(long)]
        offline: bool,
    },
    /// 查看守护进程存活状态、登录态、仓库数与已探测的本机 CLI
    Status,
    /// 管理本机设备授权与凭据状态
    Auth {
        #[command(subcommand)]
        action: AuthAction,
    },
    /// 管理本机运行节点守护进程生命周期与日志
    Daemon {
        #[command(subcommand)]
        action: DaemonAction,
    },
    /// 管理允许访问的本机 Git 仓库白名单
    Repo {
        #[command(subcommand)]
        action: RepoAction,
    },
    /// 查看或修改本机明文配置（~/.yundu-daemon/config.toml）
    Config {
        #[command(subcommand)]
        action: ConfigAction,
    },
    /// 生成指定 Shell 的自动补全脚本并输出到 stdout
    Completions {
        /// 目标 Shell（bash / zsh / fish / powershell / elvish）
        shell: Shell,
    },
    /// `auth login` 的兼容快捷入口
    #[command(hide = true)]
    Login {
        #[arg(long)]
        server: Option<String>,
        #[arg(long)]
        workspace: Option<Uuid>,
        #[arg(long)]
        no_browser: bool,
    },
    /// `auth logout` 的兼容快捷入口
    #[command(hide = true)]
    Logout {
        #[arg(long)]
        dry_run: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum AuthAction {
    /// 通过浏览器设备码完成本机运行节点授权登录
    Login {
        /// 指定控制面服务端地址（默认读取配置或 https://agents.yunduapi.dev）
        #[arg(long)]
        server: Option<String>,
        /// 顺带写入默认工作区 UUID
        #[arg(long)]
        workspace: Option<Uuid>,
        /// 不自动尝试打开系统浏览器
        #[arg(long)]
        no_browser: bool,
    },
    /// 清除本机加密保险箱中的设备访问令牌
    Logout {
        /// 仅预览将执行的操作，不实际修改本地凭据文件
        #[arg(long)]
        dry_run: bool,
    },
    /// 查看当前认证状态、凭据来源与已绑定 Agent Key 数量
    Status,
}

#[derive(Debug, Subcommand)]
pub enum DaemonAction {
    /// 启动本机守护进程（默认后台运行，防重复拉起）
    Start {
        /// 在当前终端前台运行（响应 Ctrl+C / SIGTERM 优雅退出）
        #[arg(long)]
        foreground: bool,
        /// 覆盖控制面服务端地址
        #[arg(long)]
        server: Option<String>,
        /// 覆盖目标工作区 UUID
        #[arg(long)]
        workspace: Option<Uuid>,
        /// 覆盖节点最大并发执行数（1..=100）
        #[arg(long)]
        max_concurrent: Option<usize>,
    },
    /// 优雅停止后台守护进程（先发 SIGTERM，超时或 --force 再强杀）
    Stop {
        /// 等待优雅退出的超时秒数
        #[arg(long, default_value_t = 10)]
        timeout: u64,
        /// 跳过优雅等待，立即强杀整个进程树
        #[arg(long)]
        force: bool,
    },
    /// 优雅重启后台守护进程
    Restart {
        #[arg(long)]
        server: Option<String>,
        #[arg(long)]
        workspace: Option<Uuid>,
        #[arg(long)]
        max_concurrent: Option<usize>,
        #[arg(long, default_value_t = 10)]
        timeout: u64,
    },
    /// 查看守护进程与节点综合运行状态
    Status,
    /// 查看守护进程日志或单次执行原始日志
    Logs {
        /// 显示最近多少行日志
        #[arg(short = 'n', long, default_value_t = 100)]
        lines: usize,
        /// 持续跟踪新增日志输出（类似 tail -f）
        #[arg(short, long)]
        follow: bool,
        /// 查看指定执行记录（UUID）的完整本机原始日志
        #[arg(long)]
        run: Option<Uuid>,
    },
    /// 统计本机数据目录（runs / worktrees / daemon.log）磁盘占用
    DiskUsage,
}

#[derive(Debug, Subcommand)]
pub enum RepoAction {
    /// 登记本机 Git 仓库到白名单（默认当前目录并自动从 origin 推断标识）
    #[command(visible_alias = "register")]
    Add {
        /// 本地 Git 仓库路径（默认当前目录 `.`）
        path: Option<PathBuf>,
        /// 显式指定仓库标识（如 yundu-ai/yundu-daemon）；省略时从 git origin 推断
        #[arg(long)]
        slug: Option<String>,
        /// 仅校验仓库与标识，不实际写入白名单
        #[arg(long)]
        dry_run: bool,
    },
    /// 列出已登记的全部本机仓库白名单
    List,
    /// 将仓库标识或本地路径解析为规范路径、当前分支与白名单状态
    Resolve {
        /// 仓库标识（如 org/repo）或本机路径
        target: String,
    },
    /// 从白名单中移除指定仓库
    Remove {
        /// 要移除的仓库标识
        slug: String,
        /// 仅预览将移除的条目，不实际修改白名单
        #[arg(long)]
        dry_run: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum ConfigAction {
    /// 显示生效配置及各配置项的来源（flag / env / config / default）
    Show,
    /// 设置明文配置项（server_url / workspace_id / max_concurrent_runs / downloads_base_url）
    Set { key: String, value: String },
    /// 清除指定明文配置项并恢复默认值
    Unset { key: String },
    /// 打印 config.toml 的绝对路径
    Path,
}

pub async fn run() -> u8 {
    let cli = Cli::parse();
    let out = Output::new(
        cli.global.json,
        cli.global.quiet,
        cli.global.verbose,
        cli.global.no_input,
        cli.global.no_color,
    );
    init_tracing(cli.global.verbose, cli.global.quiet);

    let result = dispatch(cli, out).await;
    match result {
        Ok(()) => 0,
        Err(err) => {
            out.print_error(&err);
            err.exit_code()
        }
    }
}

async fn dispatch(cli: Cli, out: Output) -> CliResult {
    if let Commands::Completions { shell } = cli.command {
        return doctor::completions(shell);
    }

    let dir = DataDir::open(cli.global.home)
        .map_err(|e| CliError::runtime(format!("初始化数据目录失败: {e}"), None))?;

    match cli.command {
        Commands::Doctor { offline } => doctor::run(&dir, offline, out).await,
        Commands::Status => daemon::status(&dir, out),
        Commands::Auth { action } => auth::handle(&dir, action, out).await,
        Commands::Daemon { action } => daemon::handle(dir, action, out).await,
        Commands::Repo { action } => repo::handle(&dir, action, out),
        Commands::Config { action } => config::handle(&dir, action, out),
        Commands::Login {
            server,
            workspace,
            no_browser,
        } => auth::login(&dir, server, workspace, no_browser, out).await,
        Commands::Logout { dry_run } => auth::logout(&dir, dry_run, out),
        Commands::Completions { .. } => unreachable!(),
    }
}

fn init_tracing(verbose: u8, quiet: bool) {
    if quiet && std::env::var_os("RUST_LOG").is_none() {
        return;
    }
    let default_level = match verbose {
        0 => "error",
        1 => "debug",
        _ => "trace",
    };
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new(default_level));
    let _ = tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(filter)
        .try_init();
}
