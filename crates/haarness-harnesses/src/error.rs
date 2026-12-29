use thiserror::Error;

/// Why an engine could not do what was asked. The messages are for the
/// person: they name the engine as the person knows it.
#[derive(Debug, Clone, Error)]
pub enum HarnessError {
    #[error("{engine} is not installed. {hint}")]
    NotInstalled { engine: String, hint: String },
    #[error("{engine} could not be started: {detail}")]
    Start { engine: String, detail: String },
    /// Its process ended while it was needed.
    #[error("{engine} stopped unexpectedly{detail}")]
    Exited { engine: String, detail: String },
    /// It answered a request with an error.
    #[error("{message}")]
    Refused { code: i64, message: String },
    #[error("{engine} needs you to sign in. {hint}")]
    SignIn { engine: String, hint: String },
    #[error("{engine} did not answer in time ({waiting_for})")]
    Timeout {
        engine: String,
        waiting_for: &'static str,
    },
    /// It sent something its protocol does not allow.
    #[error("{engine} sent an answer Pengby could not read: {detail}")]
    Protocol { engine: String, detail: String },
    #[error("{engine} cannot do this: {what}")]
    Unsupported { engine: String, what: &'static str },
    /// The session already runs a turn.
    #[error("{engine} is still working on the last message")]
    Busy { engine: String },
    /// There is no turn to act on.
    #[error("{engine} is not working on anything")]
    Idle { engine: String },
    /// The registry, or something from it, could not be used.
    #[error("{0}")]
    Install(String),
    /// A setting that cannot work as written.
    #[error("{0}")]
    Settings(String),
}

pub type HarnessResult<T> = Result<T, HarnessError>;
