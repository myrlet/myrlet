//! Shared request encoding for authenticated Hub operations.

use serde::Serialize;

use crate::error::ClientError;

/// Fail before sending anything, without exposing values from a serializer's diagnostic.
pub(crate) fn encode_json(value: &impl Serialize) -> Result<Vec<u8>, ClientError> {
    serde_json::to_vec(value)
        .map_err(|_| ClientError::InvalidArgument("could not encode JSON request".into()))
}
