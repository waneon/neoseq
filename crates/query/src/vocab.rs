//! The RDF vocabulary of the projection: namespaces, IRIs, and their encoding.

use crate::QueryError;
use crate::api::term_error;
use domain::GraphId;
use oxigraph::model::NamedNode;

pub const QUERY_LANGUAGE: &str = "sparql-1.1/neoseq-v1";

pub const NEO_NS: &str = "urn:neoseq:vocab:v1:";
pub const PROPERTY_NS: &str = "urn:neoseq:property:";
pub const DEFAULT_PROPERTY_NS: &str = "urn:neoseq:default-property:";
pub const PROPERTY_KEY_NS: &str = "urn:neoseq:property-key:";
pub const ENTITY_NS: &str = "urn:neoseq:entity:";
pub const MATCHES_TEXT: &str = "urn:neoseq:vocab:v1:matchesText";
pub(crate) const NEO_CONTENT: &str = "urn:neoseq:vocab:v1:content";
pub(crate) const NEO_NAME: &str = "urn:neoseq:vocab:v1:name";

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

pub(crate) fn named(value: &str) -> Result<NamedNode, QueryError> {
    NamedNode::new(value).map_err(term_error)
}

pub(crate) fn named_ref(local: &str) -> Result<NamedNode, QueryError> {
    named(&format!("{NEO_NS}{local}"))
}
