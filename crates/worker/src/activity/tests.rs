use std::borrow::Cow;

use serde_json::json;

use super::content_blocks;

#[test]
fn content_blocks_borrows_arrays_and_keeps_string_projection() {
    let expected = [json!({"type": "text", "text": "same"})];

    let array = json!({"message": {"content": [{"type": "text", "text": "same"}]}});
    let blocks = content_blocks(array.as_object().unwrap()).unwrap();
    assert!(matches!(&blocks, Cow::Borrowed(_)));
    assert_eq!(blocks.as_ref(), expected.as_slice());

    let string = json!({"message": {"content": "same"}});
    let blocks = content_blocks(string.as_object().unwrap()).unwrap();
    assert!(matches!(&blocks, Cow::Owned(_)));
    assert_eq!(blocks.as_ref(), expected.as_slice());
}
