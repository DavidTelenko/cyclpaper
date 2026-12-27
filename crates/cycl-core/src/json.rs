use serde::de::DeserializeOwned;

use crate::{Error, Result};

/// Parses JSON with `//` and `/* */` comments (JSONC). Comments are replaced by whitespace so
/// line/column positions in error messages stay accurate.
pub(crate) fn from_jsonc<T: DeserializeOwned>(path: &str, bytes: &[u8]) -> Result<T> {
    let stripped = json_comments::StripComments::new(bytes);
    serde_json::from_reader(stripped).map_err(|source| Error::Json {
        path: path.to_owned(),
        source,
    })
}

/// Returns true when the JSON document is an object containing `key` at top level.
pub(crate) fn has_top_level_key(path: &str, bytes: &[u8], key: &str) -> Result<bool> {
    let value: serde_json::Value = from_jsonc(path, bytes)?;
    Ok(value.get(key).is_some())
}
