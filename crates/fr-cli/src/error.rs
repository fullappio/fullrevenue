//! Why a command stopped: a usage error (exit 2), a failed run (exit 1), or a cancelled prompt
//! (exit 130, which this build never reaches because it prompts for nothing).

use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum CliError {
    /// The flags or arguments do not make sense; print the message and exit 2.
    #[error("{0}")]
    Usage(String),
    /// The run failed; `Failed: ` is prepended and the exit code is 1.
    #[error("{0}")]
    Failed(String),
    /// A prompt was abandoned; exit 130.
    #[error("cancelled")]
    Cancelled,
}

impl CliError {
    pub fn usage(message: impl Into<String>) -> Self {
        Self::Usage(message.into())
    }

    pub fn failed(message: impl Into<String>) -> Self {
        Self::Failed(message.into())
    }
}

/// A one-line usage line and an optional hint, as the TypeScript CLI prints them.
pub fn usage_error(usage: &str, hint: Option<&str>) -> CliError {
    let mut message = usage.to_string();
    if let Some(hint) = hint {
        message.push('\n');
        message.push_str(hint);
    }
    CliError::Usage(message)
}
