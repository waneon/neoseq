//! Browser Wasm adapter for the graph core.

use domain::{CorePortError, CorePortErrorCode};
use graph_core::GraphCore;
use sync_protocol::{Message, decode, encode};
use wasm_bindgen::prelude::*;

mod effects;
mod runtime;

pub use effects::WasmEffect;
pub use runtime::{WasmGraphRuntime, WasmRecovery};

const SYNC_MAX_FRAME_BYTES: usize = 1_048_576;

/// Keeps postcard and the versioned wire header in Rust, so browser clients do
/// not grow an independent protocol implementation that can drift.
#[wasm_bindgen(js_name = encodeSyncMessageJson)]
pub fn encode_sync_message_json(message: &str) -> Result<Vec<u8>, JsValue> {
    let message: Message = serde_json::from_str(message).map_err(js_error)?;
    encode(&message, SYNC_MAX_FRAME_BYTES).map_err(js_error)
}

#[wasm_bindgen(js_name = decodeSyncMessageJson)]
pub fn decode_sync_message_json(frame: &[u8]) -> Result<String, JsValue> {
    let message = decode(frame, SYNC_MAX_FRAME_BYTES).map_err(js_error)?;
    serde_json::to_string(&message).map_err(js_error)
}

#[wasm_bindgen(js_name = emptyVersionVector)]
pub fn empty_version_vector() -> Vec<u8> {
    graph_core::empty_version_vector()
}

#[wasm_bindgen(js_name = encodeGraphArchive)]
pub fn encode_graph_archive(
    snapshot: &[u8],
    source_graph_id: &str,
    archive_id: &str,
    exported_at: &str,
    suggested_name: Option<String>,
) -> Result<Vec<u8>, JsValue> {
    let source_graph_id = domain::GraphId::new(source_graph_id).map_err(|error| {
        js_port_error(port_error(CorePortErrorCode::InvalidArchive, error, false))
    })?;
    graph_archive::encode(
        snapshot,
        graph_archive::ArchiveMetadata {
            archive_id: archive_id.to_owned(),
            source_graph_id,
            document_schema: graph_core::SCHEMA_VERSION,
            exported_at: exported_at.to_owned(),
            suggested_name,
        },
    )
    .map_err(|error| js_port_error(map_archive_error(error)))
}

#[wasm_bindgen(js_name = decodeGraphArchive)]
pub fn decode_graph_archive(bytes: &[u8]) -> Result<WasmDecodedGraphArchive, JsValue> {
    let decoded =
        graph_archive::decode(bytes).map_err(|error| js_port_error(map_archive_error(error)))?;
    Ok(WasmDecodedGraphArchive {
        manifest_json: serde_json::to_string(&decoded.manifest).map_err(|error| {
            js_port_error(port_error(CorePortErrorCode::Internal, error, false))
        })?,
        snapshot: decoded.snapshot,
    })
}

#[wasm_bindgen]
pub struct WasmDecodedGraphArchive {
    manifest_json: String,
    snapshot: Vec<u8>,
}

#[wasm_bindgen]
impl WasmDecodedGraphArchive {
    #[wasm_bindgen(js_name = manifestJson)]
    pub fn manifest_json(&self) -> String {
        self.manifest_json.clone()
    }

    pub fn snapshot(&self) -> Vec<u8> {
        self.snapshot.clone()
    }
}

fn js_error(error: impl std::fmt::Display) -> JsValue {
    JsValue::from_str(&error.to_string())
}

fn js_port_error(error: CorePortError) -> JsValue {
    JsValue::from_str(&serialize_port_error(&error))
}

fn serialize_port_error(error: &CorePortError) -> String {
    serde_json::to_string(error)
        .expect("CorePortError contains only infallibly serializable values")
}

fn port_error(
    code: CorePortErrorCode,
    error: impl std::fmt::Display,
    retryable: bool,
) -> CorePortError {
    CorePortError {
        code,
        message: error.to_string(),
        retryable,
    }
}

fn map_archive_error(error: graph_archive::ArchiveError) -> CorePortError {
    let code = match &error {
        graph_archive::ArchiveError::ArchiveTooLarge
        | graph_archive::ArchiveError::ManifestTooLarge
        | graph_archive::ArchiveError::SnapshotTooLarge => CorePortErrorCode::ArchiveTooLarge,
        graph_archive::ArchiveError::UnsupportedVersion => CorePortErrorCode::UnsupportedArchive,
        graph_archive::ArchiveError::ChecksumMismatch => CorePortErrorCode::ArchiveChecksumMismatch,
        graph_archive::ArchiveError::InvalidEntries
        | graph_archive::ArchiveError::UnsupportedCompression
        | graph_archive::ArchiveError::InvalidManifest(_)
        | graph_archive::ArchiveError::Zip(_)
        | graph_archive::ArchiveError::Io(_) => CorePortErrorCode::InvalidArchive,
    };
    port_error(code, error, false)
}

fn map_core_error(error: graph_core::CoreError) -> CorePortError {
    port_error(error.port_code(), error, false)
}

fn js_core_error(error: graph_core::CoreError) -> JsValue {
    js_port_error(map_core_error(error))
}

fn js_invalid_request(error: impl std::fmt::Display) -> JsValue {
    js_port_error(port_error(CorePortErrorCode::InvalidRequest, error, false))
}

fn js_invalid_query(error: impl std::fmt::Display) -> JsValue {
    js_port_error(port_error(CorePortErrorCode::InvalidQuery, error, false))
}

fn js_internal_error(error: impl std::fmt::Display) -> JsValue {
    js_port_error(port_error(CorePortErrorCode::Internal, error, false))
}

/// A bare document: a simulated peer in tests, a test fixture, or an archive
/// being cloned. An open graph is a `WasmGraphRuntime` instead.
#[wasm_bindgen]
pub struct WasmGraphCore {
    inner: GraphCore,
    /// The update the last command produced.
    last_update: Vec<u8>,
}

impl WasmGraphCore {
    fn wrap(inner: GraphCore) -> Self {
        Self {
            inner,
            last_update: Vec::new(),
        }
    }
}

#[wasm_bindgen]
impl WasmGraphCore {
    #[wasm_bindgen(js_name = fromArchiveSnapshot)]
    pub fn from_archive_snapshot(
        graph_id: &str,
        peer_id: u64,
        document_schema: u32,
        snapshot: &[u8],
    ) -> Result<WasmGraphCore, JsValue> {
        let graph_id = domain::GraphId::new(graph_id).map_err(js_invalid_request)?;
        GraphCore::from_archive_snapshot(graph_id, peer_id, document_schema, snapshot)
            .map(Self::wrap)
            .map_err(js_core_error)
    }

    #[wasm_bindgen(constructor)]
    pub fn new(graph_id: &str, peer_id: u64, now: &str) -> Result<WasmGraphCore, JsValue> {
        let graph_id = domain::GraphId::new(graph_id).map_err(js_invalid_request)?;
        GraphCore::new(graph_id, peer_id, now)
            .map(Self::wrap)
            .map_err(js_core_error)
    }

    #[wasm_bindgen(js_name = fromSnapshot)]
    pub fn from_snapshot(
        graph_id: &str,
        peer_id: u64,
        snapshot: &[u8],
    ) -> Result<WasmGraphCore, JsValue> {
        let graph_id = domain::GraphId::new(graph_id).map_err(js_invalid_request)?;
        GraphCore::from_snapshot(graph_id, peer_id, snapshot)
            .map(Self::wrap)
            .map_err(js_core_error)
    }

    #[wasm_bindgen(js_name = executeJson)]
    pub fn execute_json(&mut self, command: &str, now: &str) -> Result<String, JsValue> {
        let envelope = serde_json::from_str(command).map_err(js_invalid_request)?;
        let execution = self.inner.execute(envelope, now).map_err(js_core_error)?;
        let changes = self.inner.publication(&execution);
        self.last_update = execution.update;
        serde_json::to_string(&serde_json::json!({
            "result": execution.result,
            "changes": changes,
            "semantic": execution.semantic
        }))
        .map_err(js_internal_error)
    }

    /// The update the last command produced, once.
    #[wasm_bindgen(js_name = takeUpdate)]
    pub fn take_update(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.last_update)
    }

    #[wasm_bindgen(js_name = exportSnapshot)]
    pub fn export_snapshot(&self) -> Result<Vec<u8>, JsValue> {
        self.inner.export_snapshot().map_err(js_core_error)
    }

    #[wasm_bindgen(js_name = exportCloneSnapshot)]
    pub fn export_clone_snapshot(
        &self,
        target_graph_id: &str,
        target_peer_id: u64,
    ) -> Result<Vec<u8>, JsValue> {
        let target_graph_id = domain::GraphId::new(target_graph_id).map_err(js_invalid_request)?;
        self.inner
            .export_clone_snapshot(target_graph_id, target_peer_id)
            .map_err(js_core_error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use domain::{GraphId, PageId};

    fn assert_error_code(error: CorePortError, code: CorePortErrorCode) {
        assert_eq!(error.code, code);
        assert!(!error.retryable);
        let decoded: CorePortError = serde_json::from_str(&serialize_port_error(&error)).unwrap();
        assert_eq!(decoded, error);
    }

    fn query_error(error: query::QueryError) -> CorePortError {
        graph_core::RuntimeError::Query(error).port_error()
    }

    #[test]
    fn query_failures_use_core_port_error_codes() {
        assert_error_code(
            query_error(query::QueryError::SourceBudget),
            CorePortErrorCode::QueryBudgetExceeded,
        );
        assert_error_code(
            query_error(query::QueryError::Syntax("bad query".to_owned())),
            CorePortErrorCode::InvalidQuery,
        );
        assert_error_code(
            query_error(query::QueryError::Index("broken index".to_owned())),
            CorePortErrorCode::Internal,
        );

        let encoded = serialize_port_error(&query_error(query::QueryError::RowBudget));
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&encoded).unwrap(),
            serde_json::json!({
                "code": "query_budget_exceeded",
                "message": "query output exceeds the configured row budget",
                "retryable": false
            })
        );
    }

    #[test]
    fn archive_failures_use_core_port_error_codes() {
        assert_error_code(
            map_archive_error(graph_archive::ArchiveError::SnapshotTooLarge),
            CorePortErrorCode::ArchiveTooLarge,
        );
        assert_error_code(
            map_archive_error(graph_archive::ArchiveError::ChecksumMismatch),
            CorePortErrorCode::ArchiveChecksumMismatch,
        );
        assert_error_code(
            map_archive_error(graph_archive::ArchiveError::UnsupportedVersion),
            CorePortErrorCode::UnsupportedArchive,
        );
        assert_error_code(
            map_archive_error(graph_archive::ArchiveError::InvalidEntries),
            CorePortErrorCode::InvalidArchive,
        );
        assert_error_code(
            map_archive_error(graph_archive::ArchiveError::UnsupportedCompression),
            CorePortErrorCode::InvalidArchive,
        );
    }

    #[test]
    fn graph_core_failures_preserve_cross_platform_codes() {
        assert_error_code(
            map_core_error(graph_core::CoreError::WrongGraph {
                expected: GraphId::new("expected").unwrap(),
                actual: GraphId::new("actual").unwrap(),
            }),
            CorePortErrorCode::WrongGraph,
        );
        assert_error_code(
            map_core_error(graph_core::CoreError::UnsupportedSchema(99)),
            CorePortErrorCode::UnsupportedSchema,
        );
        assert_error_code(
            map_core_error(graph_core::CoreError::PageNotFound(
                PageId::new("missing").unwrap(),
            )),
            CorePortErrorCode::TargetMissing,
        );
        assert_error_code(
            map_core_error(graph_core::CoreError::InvalidBatch("empty".to_owned())),
            CorePortErrorCode::InvalidRequest,
        );
        assert_error_code(
            map_core_error(graph_core::CoreError::PageNameConflict {
                name: "Same".to_owned(),
                existing: PageId::new("page").unwrap(),
            }),
            CorePortErrorCode::PageNameConflict,
        );
        assert_error_code(
            map_core_error(graph_core::CoreError::TagNameConflict {
                name: "Same".to_owned(),
                existing: domain::TagId::new("tag").unwrap(),
            }),
            CorePortErrorCode::TagNameConflict,
        );
        assert_error_code(
            map_core_error(graph_core::CoreError::FirstSiblingIndent),
            CorePortErrorCode::FirstSiblingIndent,
        );
        assert_error_code(
            map_core_error(graph_core::CoreError::RootBlockOutdent),
            CorePortErrorCode::RootBlockOutdent,
        );
    }
}
