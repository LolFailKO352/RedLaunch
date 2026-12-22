use thiserror::Error;

pub type Result<T> = std::result::Result<T, LauncherError>;

#[derive(Debug, Error)]
pub enum LauncherError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("HTTP error: {0}")]
    Http(#[from] reqwest::Error),

    #[error("JSON serialization error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("TOML parse error: {0}")]
    TomlDe(#[from] toml::de::Error),

    #[error("TOML serialize error: {0}")]
    TomlSer(#[from] toml::ser::Error),

    #[error("ZIP archive error: {0}")]
    Zip(#[from] zip::result::ZipError),

    #[error("Instance '{0}' not found")]
    InstanceNotFound(String),

    #[error("Instance '{0}' already exists")]
    InstanceAlreadyExists(String),

    #[error("Authentication error: {0}")]
    Auth(String),

    #[error("Java runtime error: {0}")]
    Java(String),

    #[error("Minecraft version error: {0}")]
    Version(String),

    #[error("Mod loader error: {0}")]
    Loader(String),

    #[error("Provider error ({provider}): {message}")]
    Provider { provider: String, message: String },

    #[error("Checksum mismatch for {file}: expected {expected}, got {actual}")]
    ChecksumMismatch {
        file: String,
        expected: String,
        actual: String,
    },

    #[error("{0}")]
    Other(String),
}
