use std::io;

/// Errors produced by `cycl-core`. Every variant carries the offending location so CLI output
/// can point at the exact file or archive entry.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{path}: {source}")]
    Io {
        path: String,
        #[source]
        source: io::Error,
    },
    #[error("{path}: invalid JSON: {source}")]
    Json {
        path: String,
        #[source]
        source: serde_json::Error,
    },
    #[error("{path}: {message}")]
    Image { path: String, message: String },
    #[error("{path}: invalid archive: {message}")]
    Archive { path: String, message: String },
    #[error(
        "unsafe path `{0}`: paths must be relative and must not contain `..`, `\\`, drive prefixes or a leading `/`"
    )]
    UnsafePath(String),
    #[error("{0}: not found")]
    NotFound(String),
    #[error("{path}: {message}")]
    Invalid { path: String, message: String },
}

pub type Result<T, E = Error> = std::result::Result<T, E>;

impl Error {
    pub(crate) fn invalid(path: impl Into<String>, message: impl Into<String>) -> Self {
        Self::Invalid {
            path: path.into(),
            message: message.into(),
        }
    }
}
