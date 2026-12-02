//! Properties: typed values on pages, blocks, and tags, the registry that
//! decides what each built-in key accepts and who may write it, and the query
//! document stored as the one structured value.

mod bag;
mod document;
mod error;
mod query;
mod registry;
mod rules;
mod spec;
mod value;

pub use bag::PropertyBag;
pub use document::{
    MAX_QUERY_VIEWS, PropertyDocument, QUERY_DOCUMENT_SCHEMA, QUERY_DOCUMENT_VERSION,
    QUERY_PROPERTY_KEY,
};
pub use error::PropertyError;
pub use query::{MAX_QUERY_SOURCE_BYTES, QUERY_PLAN_LIMIT, QueryPlan};
pub use registry::{REGISTRY, REGISTRY_VERSION, definition, registry_fixture};
pub use rules::{
    property_copy_policy, validate_projected_property_field, validate_property,
    validate_property_field, validate_property_shape, validate_property_target,
    validate_property_write,
};
pub use spec::{
    DocumentSpec, MissingRank, MomentSpec, PropertyAccess, PropertyCopyPolicy, PropertyOrdering,
    PropertyPlacement, PropertyShape, PropertySpec, PropertyTarget, PropertyValueSpec, StringSpec,
};
pub use value::{Cardinality, PropertyDocumentHeader, PropertyField, PropertyType, PropertyValue};
