use thiserror::Error;

/// Core errors. The messages are meant for an agent: they say what to fix and,
/// when useful, list the available names.
#[derive(Debug, Error)]
pub enum Error {
    #[error("unknown piece `{name}`. Available pieces: {available}")]
    UnknownPiece { name: String, available: String },
    #[error("unknown clip `{name}`. Available clips: {available}")]
    UnknownClip { name: String, available: String },
    #[error("unknown symbol `{name}`. Available symbols: {available}")]
    UnknownSymbol { name: String, available: String },
    #[error("invalid scene:\n- {}", .0.join("\n- "))]
    Invalid(Vec<String>),
    #[error("invalid operation: {0}")]
    InvalidOp(String),
    #[error("invalid JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("cannot render: {0}")]
    Render(String),
    #[error("cannot export: {0}")]
    Export(String),
    #[error("{0}")]
    Io(String),
}

pub type Result<T> = std::result::Result<T, Error>;

/// Readable list of names, truncated so that it does not drown the message.
pub(crate) fn list_names<'a>(names: impl IntoIterator<Item = &'a str>) -> String {
    let all: Vec<&str> = names.into_iter().collect();
    if all.is_empty() {
        return "(none)".into();
    }
    let shown: Vec<&str> = all.iter().take(40).copied().collect();
    let mut s = shown.join(", ");
    if all.len() > shown.len() {
        s.push_str(&format!(" … (+{})", all.len() - shown.len()));
    }
    s
}
