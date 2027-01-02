// Copyright (C) 2026 ankvei
//
// This program is free software: you can redistribute it and/or modify
// it under the terms of the GNU General Public License as published by
// the Free Software Foundation, either version 3 of the License, or
// (at your option) any later version.
//
// This program is distributed in the hope that it will be useful,
// but WITHOUT ANY WARRANTY; without even the implied warranty of
// MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE. See the
// GNU General Public License for more details.
//
// You should have received a copy of the GNU General Public License
// along with this program. If not, see <https://www.gnu.org/licenses/>.
use std::io;
use std::path::PathBuf;
use std::process::ExitCode;

/// Application-level error categories shared by the CLI and GUI.
#[derive(Debug, thiserror::Error)]
pub enum AppError {
    #[error("network operation {operation} failed: {detail}")]
    Network { operation: String, detail: String },
    #[error("{operation} failed for {path}: {source}")]
    Io {
        operation: String,
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("could not parse configuration {path}: {detail}")]
    ConfigParse { path: PathBuf, detail: String },
    #[error("authentication failed: {message}")]
    Auth { message: String },
    #[error("loader is incompatible: {message}")]
    LoaderCompat { message: String },
    #[error("game launch failed: {message}")]
    GameLaunch { message: String },
    #[error("operation was cancelled")]
    Cancelled,
    #[error("platform operation failed: {message}")]
    Platform { message: String },
}

/// Stable high-level category used to select UI presentation and CLI status.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorCategory {
    Network,
    Io,
    ConfigParse,
    Auth,
    LoaderCompat,
    GameLaunch,
    Cancelled,
    Platform,
}

/// A localized message key with named string parameters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserMessage {
    pub key: &'static str,
    pub arguments: Vec<MessageArgument>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MessageArgument {
    pub name: &'static str,
    pub value: String,
}

impl UserMessage {
    pub fn render(&self) -> String {
        let mut message = crate::lang::t(self.key).to_owned();
        for argument in &self.arguments {
            message = message.replace(&format!("{{{}}}", argument.name), &argument.value);
        }
        message
    }
}

impl AppError {
    pub const fn category(&self) -> ErrorCategory {
        match self {
            Self::Network { .. } => ErrorCategory::Network,
            Self::Io { .. } => ErrorCategory::Io,
            Self::ConfigParse { .. } => ErrorCategory::ConfigParse,
            Self::Auth { .. } => ErrorCategory::Auth,
            Self::LoaderCompat { .. } => ErrorCategory::LoaderCompat,
            Self::GameLaunch { .. } => ErrorCategory::GameLaunch,
            Self::Cancelled => ErrorCategory::Cancelled,
            Self::Platform { .. } => ErrorCategory::Platform,
        }
    }

    /// Numeric process status reserved for this error category.
    ///
    /// All values are non-zero so every `AppError` is a failed command.
    pub const fn exit_code_value(&self) -> u8 {
        match self.category() {
            ErrorCategory::Network => 10,
            ErrorCategory::Io => 11,
            ErrorCategory::ConfigParse => 12,
            ErrorCategory::Auth => 13,
            ErrorCategory::LoaderCompat => 14,
            ErrorCategory::GameLaunch => 15,
            ErrorCategory::Cancelled => 16,
            ErrorCategory::Platform => 17,
        }
    }

    pub fn exit_code(&self) -> ExitCode {
        ExitCode::from(self.exit_code_value())
    }

    /// Returns the translation key and parameters without binding the message
    /// to the current UI language. The caller can render it when presenting it.
    pub fn user_message(&self) -> UserMessage {
        let mut arguments = Vec::new();
        let key = match self {
            Self::Network { operation, detail } => {
                arguments.push(MessageArgument {
                    name: "operation",
                    value: operation.clone(),
                });
                arguments.push(MessageArgument {
                    name: "detail",
                    value: detail.clone(),
                });
                "app.error.network"
            }
            Self::Io {
                operation,
                path,
                source,
            } => {
                arguments.push(MessageArgument {
                    name: "operation",
                    value: operation.clone(),
                });
                arguments.push(MessageArgument {
                    name: "path",
                    value: path.display().to_string(),
                });
                arguments.push(MessageArgument {
                    name: "detail",
                    value: source.to_string(),
                });
                "app.error.io"
            }
            Self::ConfigParse { path, detail } => {
                arguments.push(MessageArgument {
                    name: "path",
                    value: path.display().to_string(),
                });
                arguments.push(MessageArgument {
                    name: "detail",
                    value: detail.clone(),
                });
                "app.error.config_parse"
            }
            Self::Auth { message } => {
                arguments.push(MessageArgument {
                    name: "detail",
                    value: message.clone(),
                });
                "app.error.auth"
            }
            Self::LoaderCompat { message } => {
                arguments.push(MessageArgument {
                    name: "detail",
                    value: message.clone(),
                });
                "app.error.loader_compat"
            }
            Self::GameLaunch { message } => {
                arguments.push(MessageArgument {
                    name: "detail",
                    value: message.clone(),
                });
                "app.error.game_launch"
            }
            Self::Cancelled => "app.error.cancelled",
            Self::Platform { message } => {
                arguments.push(MessageArgument {
                    name: "detail",
                    value: message.clone(),
                });
                "app.error.platform"
            }
        };
        UserMessage { key, arguments }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_errors() -> Vec<AppError> {
        vec![
            AppError::Network {
                operation: "fetch metadata".to_owned(),
                detail: "connection refused".to_owned(),
            },
            AppError::Io {
                operation: "read".to_owned(),
                path: PathBuf::from("settings.json"),
                source: io::Error::other("access denied"),
            },
            AppError::ConfigParse {
                path: PathBuf::from("settings.json"),
                detail: "invalid JSON".to_owned(),
            },
            AppError::Auth {
                message: "invalid credentials".to_owned(),
            },
            AppError::LoaderCompat {
                message: "unsupported version".to_owned(),
            },
            AppError::GameLaunch {
                message: "Java was not found".to_owned(),
            },
            AppError::Cancelled,
            AppError::Platform {
                message: "unsupported platform".to_owned(),
            },
        ]
    }

    #[test]
    fn every_category_has_a_distinct_nonzero_cli_exit_code() {
        let errors = sample_errors();
        let codes = errors
            .iter()
            .map(AppError::exit_code_value)
            .collect::<std::collections::HashSet<_>>();
        assert_eq!(codes.len(), errors.len());
        assert!(codes.iter().all(|code| *code != 0));
    }

    #[test]
    fn every_category_has_a_localized_user_message() {
        let errors = sample_errors();
        for error in errors {
            let message = error.user_message();
            assert!(message.key.starts_with("app.error."));
            assert!(!message.render().is_empty());
        }
    }

    #[test]
    fn user_message_substitutes_context_parameters() {
        let error = AppError::Io {
            operation: "read".to_owned(),
            path: PathBuf::from("profile.json"),
            source: io::Error::other("permission denied"),
        };
        let message = error.user_message();
        assert!(message.arguments.iter().any(|arg| arg.name == "path"));
        assert!(message.arguments.iter().any(|arg| arg.name == "detail"));
    }
}
