use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};
use uuid::Uuid;

struct TempDir(PathBuf);
impl TempDir {
    fn new(label: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "yundu-cli-contract-{label}-{}",
            Uuid::new_v4().simple()
        ));
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
    fn path(&self) -> &Path {
        &self.0
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn run_yundu(home: &Path, args: &[&str], envs: &[(&str, &str)]) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_yundu"));
    cmd.env_remove("YUNDU_SERVER_URL")
        .env_remove("YUNDU_WORKSPACE_ID")
        .env_remove("YUNDU_DEVICE_TOKEN")
        .env_remove("YUNDU_MAX_CONCURRENT")
        .env_remove("YUNDU_DOWNLOADS_URL")
        .env("YUNDU_DAEMON_NO_KEYCHAIN", "1")
        .env("YUNDU_DAEMON_HOME", home)
        .args(args);
    for (k, v) in envs {
        cmd.env(k, v);
    }
    cmd.output().unwrap()
}

fn parse_json_stdout(out: &Output) -> Value {
    let text = String::from_utf8_lossy(&out.stdout);
    serde_json::from_str(&text).unwrap_or_else(|e| {
        panic!(
            "invalid JSON stdout ({e}): {text}\nstderr={}",
            String::from_utf8_lossy(&out.stderr)
        )
    })
}

fn init_git_repo_with_origin(dir: &Path, remote: &str) {
    for args in [
        &["init", "-b", "main"][..],
        &["config", "user.email", "test@yundu.dev"][..],
        &["config", "user.name", "Yundu Test"][..],
        &["remote", "add", "origin", remote][..],
    ] {
        let status = Command::new("git")
            .current_dir(dir)
            .args(args)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?} failed");
    }
    fs::write(dir.join("README.md"), "# Demo\n").unwrap();
    for args in [&["add", "."][..], &["commit", "-m", "init"][..]] {
        let status = Command::new("git")
            .current_dir(dir)
            .args(args)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?} failed");
    }
}

#[test]
fn help_includes_examples_env_and_all_primary_commands() {
    let tmp = TempDir::new("help");
    let out = run_yundu(tmp.path(), &["--help"], &[]);
    assert!(out.status.success());
    let text = String::from_utf8_lossy(&out.stdout);
    for expected in [
        "EXAMPLES:",
        "ENVIRONMENT:",
        "doctor",
        "auth",
        "daemon",
        "repo",
        "config",
        "completions",
        "--json",
        "--no-input",
        "--no-color",
    ] {
        assert!(
            text.contains(expected),
            "missing `{expected}` in help:\n{text}"
        );
    }
}

#[test]
fn doctor_offline_succeeds_without_auth_and_reports_env_auth_source() {
    let tmp = TempDir::new("doctor");

    // 1. Missing auth still exits 0 and reports missing setup cleanly.
    let out = run_yundu(tmp.path(), &["--json", "doctor", "--offline"], &[]);
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let body = parse_json_stdout(&out);
    assert_eq!(body["ok"], true);
    assert_eq!(body["data"]["ready"], false);
    assert_eq!(body["data"]["auth"]["authenticated"], false);
    assert_eq!(body["data"]["auth"]["source"], "missing");
    assert!(body["data"]["next_steps"].as_array().unwrap().len() >= 2);

    // 2. Env token + workspace makes offline doctor ready without exposing full token.
    let ws = Uuid::new_v4().to_string();
    let secret_tok = "yda_secret_env_token_987654321";
    let out2 = run_yundu(
        tmp.path(),
        &["doctor", "--offline", "--json"],
        &[
            ("YUNDU_DEVICE_TOKEN", secret_tok),
            ("YUNDU_WORKSPACE_ID", &ws),
        ],
    );
    assert!(out2.status.success());
    let raw = String::from_utf8_lossy(&out2.stdout);
    assert!(
        !raw.contains(secret_tok),
        "full token must never appear in stdout"
    );
    let body2 = parse_json_stdout(&out2);
    assert_eq!(body2["data"]["ready"], true);
    assert_eq!(body2["data"]["auth"]["source"], "env");
    assert_eq!(body2["data"]["auth"]["token_prefix"], "yda_secr...");
    assert_eq!(body2["data"]["config"]["workspace_id"]["source"], "env");
}

#[test]
fn config_precedence_validation_and_exit_codes() {
    let tmp = TempDir::new("config");
    let ws = Uuid::new_v4().to_string();

    let set_ok = run_yundu(
        tmp.path(),
        &["--json", "config", "set", "workspace_id", &ws],
        &[],
    );
    assert!(set_ok.status.success());
    let body = parse_json_stdout(&set_ok);
    assert_eq!(body["ok"], true);
    assert_eq!(body["data"]["config"]["workspace_id"], ws);

    // Env overrides config.toml and reports source="env".
    let show = run_yundu(
        tmp.path(),
        &["--json", "config", "show"],
        &[("YUNDU_SERVER_URL", "http://127.0.0.1:8082")],
    );
    assert!(show.status.success());
    let show_body = parse_json_stdout(&show);
    assert_eq!(
        show_body["data"]["effective"]["server_url"]["value"],
        "http://127.0.0.1:8082"
    );
    assert_eq!(
        show_body["data"]["effective"]["server_url"]["source"],
        "env"
    );
    assert_eq!(
        show_body["data"]["effective"]["workspace_id"]["source"],
        "config"
    );

    // Invalid URL returns exit code 2 + structured JSON error envelope.
    let bad = run_yundu(
        tmp.path(),
        &["--json", "config", "set", "server_url", "not-a-url"],
        &[],
    );
    assert_eq!(bad.status.code(), Some(2));
    let bad_body = parse_json_stdout(&bad);
    assert_eq!(bad_body["ok"], false);
    assert_eq!(bad_body["error"]["code"], "INVALID_INPUT");

    // Unset reverts to default.
    let unset = run_yundu(
        tmp.path(),
        &["--json", "config", "unset", "workspace_id"],
        &[],
    );
    assert!(unset.status.success());
}

#[test]
fn repo_add_auto_slug_dry_run_resolve_and_remove_contract() {
    let tmp = TempDir::new("repo");
    let home = tmp.path().join("home");
    let repo_dir = tmp.path().join("sample-repo");
    fs::create_dir_all(&repo_dir).unwrap();
    init_git_repo_with_origin(&repo_dir, "git@github.com:yundu-ai/sample-repo.git");

    // Dry-run validates and infers slug without persisting.
    let dry = run_yundu(
        &home,
        &[
            "--json",
            "repo",
            "add",
            repo_dir.to_str().unwrap(),
            "--dry-run",
        ],
        &[],
    );
    assert!(
        dry.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&dry.stderr)
    );
    let dry_body = parse_json_stdout(&dry);
    assert_eq!(dry_body["data"]["dry_run"], true);
    assert_eq!(dry_body["data"]["slug"], "yundu-ai/sample-repo");

    let list_empty = parse_json_stdout(&run_yundu(&home, &["--json", "repo", "list"], &[]));
    assert_eq!(list_empty["data"]["repos"].as_array().unwrap().len(), 0);

    // Real add persists.
    let add = run_yundu(
        &home,
        &["--json", "repo", "add", repo_dir.to_str().unwrap()],
        &[],
    );
    assert!(add.status.success());

    // Resolve by slug and by local path both work.
    let by_slug = parse_json_stdout(&run_yundu(
        &home,
        &["--json", "repo", "resolve", "yundu-ai/sample-repo"],
        &[],
    ));
    assert_eq!(by_slug["data"]["allowed"], true);
    assert_eq!(by_slug["data"]["default_branch"], "main");

    let by_path = parse_json_stdout(&run_yundu(
        &home,
        &["--json", "repo", "resolve", repo_dir.to_str().unwrap()],
        &[],
    ));
    assert_eq!(by_path["data"]["slug"], "yundu-ai/sample-repo");
    assert_eq!(by_path["data"]["allowed"], true);

    // Remove dry-run preserves, real remove deletes, second remove exits 5 (NOT_FOUND).
    assert!(run_yundu(
        &home,
        &[
            "--json",
            "repo",
            "remove",
            "yundu-ai/sample-repo",
            "--dry-run"
        ],
        &[],
    )
    .status
    .success());
    assert!(run_yundu(
        &home,
        &["--json", "repo", "remove", "yundu-ai/sample-repo"],
        &[]
    )
    .status
    .success());
    let missing = run_yundu(
        &home,
        &["--json", "repo", "remove", "yundu-ai/sample-repo"],
        &[],
    );
    assert_eq!(missing.status.code(), Some(5));
    assert_eq!(parse_json_stdout(&missing)["error"]["code"], "NOT_FOUND");
}

#[test]
fn daemon_auth_guard_stale_pid_cleanup_completions_and_no_color() {
    let tmp = TempDir::new("daemon");
    let home = tmp.path().join("home");
    fs::create_dir_all(&home).unwrap();

    // Starting daemon without auth returns exit code 3 (AUTH_REQUIRED).
    let no_auth = run_yundu(&home, &["--json", "daemon", "start"], &[]);
    assert_eq!(no_auth.status.code(), Some(3));
    assert_eq!(
        parse_json_stdout(&no_auth)["error"]["code"],
        "AUTH_REQUIRED"
    );

    // Stale PID file is detected and cleaned by daemon stop.
    fs::write(home.join("daemon.pid"), "999999").unwrap();
    let stop = run_yundu(&home, &["--json", "daemon", "stop"], &[]);
    assert!(stop.status.success());
    let stop_body = parse_json_stdout(&stop);
    assert_eq!(stop_body["data"]["outcome"], "not_running");
    assert_eq!(stop_body["data"]["stale_pid_cleaned"], true);
    assert!(!home.join("daemon.pid").exists());

    // `--follow` with `--json` is rejected with exit code 2.
    let bad_logs = run_yundu(&home, &["--json", "daemon", "logs", "--follow"], &[]);
    assert_eq!(bad_logs.status.code(), Some(2));
    assert_eq!(
        parse_json_stdout(&bad_logs)["error"]["code"],
        "INVALID_INPUT"
    );

    // Shell completions generate valid zsh completion output.
    let comp = run_yundu(&home, &["completions", "zsh"], &[]);
    assert!(comp.status.success());
    assert!(String::from_utf8_lossy(&comp.stdout).contains("#compdef yundu"));

    // NO_COLOR disables ANSI escapes in human mode.
    let status = run_yundu(&home, &["status"], &[("NO_COLOR", "1")]);
    assert!(status.status.success());
    assert!(!String::from_utf8_lossy(&status.stdout).contains('\x1b'));
}
