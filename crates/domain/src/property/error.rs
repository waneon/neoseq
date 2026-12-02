use super::{Cardinality, PropertyTarget, PropertyType, value::MAX_PROPERTY_STRING_BYTES};
use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum PropertyError {
    #[error("property {key} expects {expected:?}, got {actual:?}")]
    WrongType {
        key: String,
        expected: PropertyType,
        actual: PropertyType,
    },
    #[error("property {key} is {expected:?}, not {actual:?}")]
    WrongCardinality {
        key: String,
        expected: Cardinality,
        actual: Cardinality,
    },
    #[error("property {key} does not allow string value {value:?}")]
    InvalidString { key: String, value: String },
    #[error("property number must be finite")]
    NonFiniteNumber,
    #[error("property string exceeds {max} bytes", max = MAX_PROPERTY_STRING_BYTES)]
    StringTooLong,
    #[error("property {key} is not valid on {target:?}")]
    InvalidTarget { key: String, target: PropertyTarget },
    #[error("property {0} is managed by the core")]
    CoreManaged(String),
    #[error("single-valued property {0} contains more than one value")]
    TooManySingleValues(String),
    #[error("property bag contains duplicate key {0}")]
    DuplicateKey(String),
    #[error("unsupported property document {schema} v{version}")]
    UnsupportedDocument { schema: String, version: u32 },
    #[error("invalid property document: {0}")]
    InvalidDocument(String),
    #[error("property document {0} requires a document-specific command")]
    DocumentCommandRequired(String),
}
