use thiserror::Error;

#[derive(Debug, Error)]
pub enum Error {
    #[error("graph: {0}")]
    Core(#[from] synapse_core::Error),
    #[error("sqlite: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("http: {0}")]
    Http(#[from] reqwest::Error),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("unauthorized: check the auth token")]
    Unauthorized,
    /// The token is valid but not for this (another graph, or read-only).
    #[error("forbidden: {0}")]
    Forbidden(String),
    #[error("server returned {status}: {message}")]
    Status { status: u16, message: String },
    #[error("protocol: {0}")]
    Protocol(String),
    #[error("wrong passphrase")]
    WrongPassphrase,
    /// Encrypted sync refused to go on: nothing was sent or accepted unencrypted.
    #[error("{0}")]
    Encryption(String),
    #[error("encryption: {0}")]
    Crypto(#[from] synapse_crypto::Error),
    #[error("background task failed: {0}")]
    Task(String),
}

impl Error {
    /// Why the server will not store a blob (too large, or no space left), if that is the
    /// error. Other ops can still be pushed.
    pub fn blob_refused(&self) -> Option<&str> {
        match self {
            Error::Status {
                status: 413 | 507,
                message,
            } => Some(message),
            _ => None,
        }
    }

    /// True when the server could not be reached (as opposed to rejecting a request).
    pub fn is_offline(&self) -> bool {
        match self {
            Error::Http(e) => e.is_connect() || e.is_timeout() || e.is_request() && !e.is_status(),
            Error::Io(e) => matches!(
                e.kind(),
                std::io::ErrorKind::ConnectionRefused
                    | std::io::ErrorKind::ConnectionReset
                    | std::io::ErrorKind::TimedOut
                    | std::io::ErrorKind::UnexpectedEof
            ),
            _ => false,
        }
    }
}

pub type Result<T> = std::result::Result<T, Error>;
