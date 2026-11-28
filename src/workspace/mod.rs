//! 本机仓库白名单登记、校验与隔离 Git 工作目录管理。

pub mod git;
pub mod registry;

pub use git::{
    collect_diff_summary, extract_pr_url, prepare_isolated_workspace, PreparedWorkspace,
    WorkspaceSpec,
};
pub use registry::{infer_slug_from_git, RepoRegistry, RepoStore, ResolvedRepo};
