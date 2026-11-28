//! 结构化 CLI 错误类型与确定性退出码约定。

use crate::adapters::scrub_secrets;
use serde::Serialize;
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ErrorCode {
    RuntimeError,
    InvalidInput,
    AuthRequired,
    NetworkError,
    Conflict,
    NotFound,
}

impl ErrorCode {
    pub fn exit_code(self) -> u8 {
        match self {
            Self::RuntimeError => 1,
            Self::InvalidInput => 2,
            Self::AuthRequired => 3,
            Self::NetworkError => 4,
            Self::Conflict | Self::NotFound => 5,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct CliError {
    pub code: ErrorCode,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
}

impl CliError {
    pub fn new(code: ErrorCode, message: impl Into<String>, hint: Option<String>) -> Self {
        Self {
            code,
            message: scrub_secrets(&message.into()),
            hint: hint.map(|h| scrub_secrets(&h)),
        }
    }

    pub fn invalid(message: impl Into<String>, hint: Option<&str>) -> Self {
        Self::new(ErrorCode::InvalidInput, message, hint.map(str::to_owned))
    }

    pub fn auth(message: impl Into<String>, hint: Option<&str>) -> Self {
        Self::new(ErrorCode::AuthRequired, message, hint.map(str::to_owned))
    }

    pub fn network(message: impl Into<String>, hint: Option<&str>) -> Self {
        Self::new(ErrorCode::NetworkError, message, hint.map(str::to_owned))
    }

    pub fn conflict(message: impl Into<String>, hint: Option<&str>) -> Self {
        Self::new(ErrorCode::Conflict, message, hint.map(str::to_owned))
    }

    pub fn not_found(message: impl Into<String>, hint: Option<&str>) -> Self {
        Self::new(ErrorCode::NotFound, message, hint.map(str::to_owned))
    }

    pub fn runtime(message: impl Into<String>, hint: Option<&str>) -> Self {
        Self::new(ErrorCode::RuntimeError, message, hint.map(str::to_owned))
    }

    pub fn exit_code(&self) -> u8 {
        self.code.exit_code()
    }
}

impl fmt::Display for CliError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for CliError {}

impl From<anyhow::Error> for CliError {
    fn from(err: anyhow::Error) -> Self {
        Self::runtime(format!("{err:#}"), None)
    }
}

pub type CliResult<T = ()> = Result<T, CliError>;
