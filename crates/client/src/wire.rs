//! Request encoding shared by the Task and Worker operation modules.

use serde::Serialize;

/// Serialize a request DTO once into the exact bytes sent on the wire.
///
/// These DTOs contain only strings, numbers, options, and maps, so serialization
/// cannot fail; a failure here is a programming error rather than a Hub response.
pub fn encode_json<T: Serialize>(value: &T) -> Vec<u8> {
    serde_json::to_vec(value).expect("request DTOs always serialize")
}
