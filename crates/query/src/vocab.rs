//! The RDF vocabulary of the projection: namespaces, IRIs, and their encoding.

use crate::QueryError;
use crate::api::term_error;
use crate::index::text::TextPosition;
use domain::GraphId;
use oxigraph::model::NamedNode;

pub use domain::QUERY_LANGUAGE;

pub const NEO_NS: &str = "urn:neoseq:vocab:v1:";
pub const PROPERTY_NS: &str = "urn:neoseq:property:";
pub const DEFAULT_PROPERTY_NS: &str = "urn:neoseq:default-property:";
pub const PROPERTY_KEY_NS: &str = "urn:neoseq:property-key:";
pub const ENTITY_NS: &str = "urn:neoseq:entity:";
pub const MATCHES_TEXT: &str = "urn:neoseq:vocab:v1:matchesText";
pub const STARTS_WITH_TEXT: &str = "urn:neoseq:vocab:v1:startsWithText";
pub const ENDS_WITH_TEXT: &str = "urn:neoseq:vocab:v1:endsWithText";
pub(crate) const NEO_CONTENT: &str = "urn:neoseq:vocab:v1:content";
pub(crate) const NEO_NAME: &str = "urn:neoseq:vocab:v1:name";

/// Where a versioned text function looks for its needle, or `None` for any
/// other function. The three share one analyzer and differ only in position.
pub(crate) fn text_function(function: &str) -> Option<TextPosition> {
    match function {
        MATCHES_TEXT => Some(TextPosition::Anywhere),
        STARTS_WITH_TEXT => Some(TextPosition::Start),
        ENDS_WITH_TEXT => Some(TextPosition::End),
        _ => None,
    }
}

pub fn entity_iri(graph_id: &GraphId, kind: &str, id: &str) -> Result<NamedNode, QueryError> {
    let kind = if kind == "tag" { "page" } else { kind };
    named(&format!(
        "{ENTITY_NS}{}:{kind}:{}",
        encode_component(graph_id.as_str()),
        encode_component(id)
    ))
}

pub(crate) fn encode_component(value: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut encoded = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            encoded.push(char::from(byte));
        } else {
            encoded.push('%');
            encoded.push(char::from(HEX[(byte >> 4) as usize]));
            encoded.push(char::from(HEX[(byte & 0x0f) as usize]));
        }
    }
    encoded
}

/// The inverse of [`encode_component`]. Malformed escapes stay as written.
pub(crate) fn decode_component(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        let escaped = (bytes[index] == b'%')
            .then(|| value.get(index + 1..index + 3))
            .flatten()
            .and_then(|hex| u8::from_str_radix(hex, 16).ok());
        if let Some(byte) = escaped {
            decoded.push(byte);
            index += 3;
        } else {
            decoded.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

pub(crate) fn named(value: &str) -> Result<NamedNode, QueryError> {
    NamedNode::new(value).map_err(term_error)
}

pub(crate) fn named_ref(local: &str) -> Result<NamedNode, QueryError> {
    named(&format!("{NEO_NS}{local}"))
}
