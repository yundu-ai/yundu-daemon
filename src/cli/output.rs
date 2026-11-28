//! 双模式输出渲染器（人类可读文本 / 稳定 `--json` 信封）、流分离与 `NO_COLOR`/TTY 感知。

use super::error::CliError;
use serde::Serialize;
use std::io::IsTerminal;

#[derive(Debug, Clone, Copy)]
pub struct Output {
    pub json: bool,
    pub quiet: bool,
    pub verbose: u8,
    pub no_input: bool,
    pub color: bool,
}

#[derive(Serialize)]
struct OkEnvelope<'a, T: Serialize> {
    ok: bool,
    data: &'a T,
}

#[derive(Serialize)]
struct ErrEnvelope<'a> {
    ok: bool,
    error: &'a CliError,
}

impl Output {
    pub fn new(json: bool, quiet: bool, verbose: u8, no_input: bool, no_color: bool) -> Self {
        let env_no_color = std::env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty());
        let is_tty = std::io::stdout().is_terminal();
        let color = !json && !no_color && !env_no_color && is_tty;
        Self {
            json,
            quiet,
            verbose,
            no_input,
            color,
        }
    }

    pub fn print_json<T: Serialize>(&self, data: &T) {
        let envelope = OkEnvelope { ok: true, data };
        if let Ok(text) = serde_json::to_string_pretty(&envelope) {
            println!("{text}");
        }
    }

    pub fn print_error(&self, err: &CliError) {
        if self.json {
            let envelope = ErrEnvelope {
                ok: false,
                error: err,
            };
            if let Ok(text) = serde_json::to_string_pretty(&envelope) {
                println!("{text}");
            }
            return;
        }
        let err_label = if self.color && std::io::stderr().is_terminal() {
            "\x1b[31merror\x1b[0m"
        } else {
            "error"
        };
        eprintln!("{err_label}: {}", err.message);
        if let Some(hint) = &err.hint {
            let hint_label = if self.color && std::io::stderr().is_terminal() {
                "\x1b[36mhint\x1b[0m"
            } else {
                "hint"
            };
            eprintln!("{hint_label}: {hint}");
        }
    }

    /// 进度与诊断信息仅写 `stderr`，永不污染 `stdout` 管道与 `--json` 输出。
    pub fn note(&self, msg: &str) {
        if !self.quiet {
            eprintln!("{msg}");
        }
    }

    pub fn style_ok(&self, text: &str) -> String {
        if self.color {
            format!("\x1b[32m{text}\x1b[0m")
        } else {
            text.to_owned()
        }
    }

    pub fn style_warn(&self, text: &str) -> String {
        if self.color {
            format!("\x1b[33m{text}\x1b[0m")
        } else {
            text.to_owned()
        }
    }

    pub fn style_dim(&self, text: &str) -> String {
        if self.color {
            format!("\x1b[2m{text}\x1b[0m")
        } else {
            text.to_owned()
        }
    }
}
