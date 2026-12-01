//! The graph runtime for the browser Worker. Rust decides; the TypeScript
//! executor performs each effect against IndexedDB and reports the outcome.

use crate::effects::{WasmEffect, outcome, wasm_effect};
use crate::{js_internal_error, js_invalid_request};
use graph_core::{
    Completion, DEFAULT_EVENT_CAPACITY, GraphRuntime, Machine, Recovery, RuntimeError,
    StoredReplica,
};
use sync_protocol::{ContentId, Message, Update, encode};
use wasm_bindgen::prelude::*;

fn js_runtime_error(error: RuntimeError) -> JsValue {
    crate::js_port_error(error.port_error())
}

/// Opening a replica: the executor answers its effects, then takes the runtime.
#[wasm_bindgen]
pub struct WasmRecovery {
    inner: Recovery,
}

#[wasm_bindgen]
impl WasmRecovery {
    #[wasm_bindgen(constructor)]
    pub fn new(
        graph_id: &str,
        replica_id: u64,
        schema_version: u32,
        now: &str,
    ) -> Result<WasmRecovery, JsValue> {
        let graph_id = domain::GraphId::new(graph_id).map_err(js_invalid_request)?;
        let inner = Recovery::start(
            graph_id,
            StoredReplica {
                replica_id,
                schema_version,
            },
            now,
        )
        .map_err(js_runtime_error)?;
        Ok(Self { inner })
    }

    #[wasm_bindgen(js_name = nextEffect)]
    pub fn next_effect(&mut self) -> Option<WasmEffect> {
        self.inner.next_effect().map(wasm_effect)
    }

    pub fn resume(
        &mut self,
        kind: &str,
        json: &str,
        payloads: &[u8],
        lengths: &[u32],
    ) -> Result<(), JsValue> {
        self.inner.resume(outcome(kind, json, payloads, lengths)?);
        Ok(())
    }

    /// The recovery report, once every effect has been answered.
    #[wasm_bindgen(js_name = reportJson)]
    pub fn report_json(&self) -> Result<String, JsValue> {
        let report = self
            .inner
            .report()
            .ok_or_else(|| js_internal_error("recovery has not finished"))?;
        Ok(serde_json::json!({
            "checkpoint_sequence": report.checkpoint_sequence,
            "replayed_updates": report.replayed_updates,
            "quarantined_records": report.quarantined_records,
        })
        .to_string())
    }

    /// The opened runtime, or the recovery failure as a CorePort error.
    pub fn finish(self) -> Result<WasmGraphRuntime, JsValue> {
        let (inner, _) = self
            .inner
            .finish(DEFAULT_EVENT_CAPACITY)
            .map_err(js_runtime_error)?;
        Ok(WasmGraphRuntime {
            inner,
            frame: Vec::new(),
        })
    }
}

/// One open graph.
#[wasm_bindgen]
pub struct WasmGraphRuntime {
    inner: GraphRuntime,
    /// The encoded frame of the last finished `nextFrame`.
    frame: Vec<u8>,
}

#[wasm_bindgen]
impl WasmGraphRuntime {
    #[wasm_bindgen(js_name = nextEffect)]
    pub fn next_effect(&mut self) -> Option<WasmEffect> {
        self.inner.next_effect().map(wasm_effect)
    }

    pub fn resume(
        &mut self,
        kind: &str,
        json: &str,
        payloads: &[u8],
        lengths: &[u32],
    ) -> Result<(), JsValue> {
        self.inner.resume(outcome(kind, json, payloads, lengths)?);
        Ok(())
    }

    /// The finished operation's result as JSON, or its CorePort error.
    pub fn finish(&mut self) -> Result<String, JsValue> {
        let value = match self.inner.finish().map_err(js_runtime_error)? {
            Completion::Opened(_) => return Err(js_internal_error("unexpected open")),
            Completion::Saved(save_status) => {
                serde_json::json!({ "kind": "saved", "save_status": save_status })
            }
            Completion::Imported { receipt, changes } => serde_json::json!({
                "kind": "imported",
                "local_sequence": receipt.local_sequence,
                "checksum": receipt.checksum,
                "changes": changes,
            }),
            Completion::Closed => serde_json::json!({ "kind": "closed" }),
            Completion::Frame(None) => serde_json::json!({ "kind": "frame", "message_id": null }),
            Completion::Frame(Some(update)) => {
                let message_id = update.message_id.clone();
                self.frame = encode_update(update)?;
                serde_json::json!({ "kind": "frame", "message_id": message_id })
            }
            Completion::Acknowledged => serde_json::json!({ "kind": "acknowledged" }),
            Completion::Replaced => serde_json::json!({ "kind": "replaced" }),
        };
        Ok(value.to_string())
    }

    /// The encoded Update frame the last `nextFrame` finished with.
    #[wasm_bindgen(js_name = takeFrame)]
    pub fn take_frame(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.frame)
    }

    #[wasm_bindgen(js_name = executeJson)]
    pub fn execute_json(&mut self, command: &str, now: &str) -> Result<String, JsValue> {
        let envelope = serde_json::from_str(command).map_err(js_invalid_request)?;
        let executed = self
            .inner
            .execute(envelope, now)
            .map_err(js_runtime_error)?;
        Ok(
            serde_json::json!({ "result": executed.result, "changes": executed.changes })
                .to_string(),
        )
    }

    #[wasm_bindgen(js_name = retryPending)]
    pub fn retry_pending(&mut self) -> Result<(), JsValue> {
        self.inner.retry_pending().map_err(js_runtime_error)
    }

    #[wasm_bindgen(js_name = importRemote)]
    pub fn import_remote(&mut self, update: &[u8], now: &str) -> Result<(), JsValue> {
        self.inner
            .import_remote(update.to_vec(), now)
            .map_err(js_runtime_error)
    }

    pub fn close(&mut self, now: &str) -> Result<(), JsValue> {
        self.inner.close(now).map_err(js_runtime_error)
    }

    #[wasm_bindgen(js_name = configureSync)]
    pub fn configure_sync(&mut self) {
        self.inner.configure_sync();
    }

    #[wasm_bindgen(js_name = nextFrame)]
    pub fn next_frame(&mut self) -> Result<(), JsValue> {
        self.inner.next_frame().map_err(js_runtime_error)
    }

    pub fn acknowledge(&mut self, message_id: &str) -> Result<(), JsValue> {
        self.inner.acknowledge(message_id).map_err(js_runtime_error)
    }

    #[wasm_bindgen(js_name = replaceHistory)]
    pub fn replace_history(
        &mut self,
        checkpoint: &[u8],
        history_epoch: u64,
        server_version_vector: &[u8],
        now: &str,
    ) -> Result<(), JsValue> {
        self.inner
            .replace_history(
                checkpoint.to_vec(),
                history_epoch,
                server_version_vector.to_vec(),
                now,
            )
            .map_err(js_runtime_error)
    }

    #[wasm_bindgen(js_name = isDirty)]
    pub fn is_dirty(&self) -> bool {
        self.inner.is_dirty_unsaved()
    }

    #[wasm_bindgen(js_name = summaryJson)]
    pub fn summary_json(&self) -> Result<String, JsValue> {
        let summary = self.inner.read_summary().map_err(js_runtime_error)?;
        serde_json::to_string(&summary).map_err(js_internal_error)
    }

    #[wasm_bindgen(js_name = outlineSnapshotJson)]
    pub fn outline_snapshot_json(&self, owner: &str) -> Result<String, JsValue> {
        let owner: domain::OutlineOwner =
            serde_json::from_str(owner).map_err(js_invalid_request)?;
        let outline = self.inner.read_outline(&owner).map_err(js_runtime_error)?;
        serde_json::to_string(&outline).map_err(js_internal_error)
    }

    #[wasm_bindgen(js_name = queryJson)]
    pub fn query_json(&mut self, request: &str) -> Result<String, JsValue> {
        let request: query::AuthoredQueryRequest =
            serde_json::from_str(request).map_err(crate::js_invalid_query)?;
        let result = self
            .inner
            .query_authored(request)
            .map_err(js_runtime_error)?;
        serde_json::to_string(&result).map_err(js_internal_error)
    }

    #[wasm_bindgen(js_name = queryIndexReady)]
    pub fn query_index_ready(&self) -> bool {
        self.inner.query_index_ready()
    }

    #[wasm_bindgen(js_name = subscribeJson)]
    pub fn subscribe_json(&self, after_cursor: u64) -> Result<String, JsValue> {
        serde_json::to_string(&self.inner.subscribe(after_cursor)).map_err(js_internal_error)
    }

    #[wasm_bindgen(js_name = versionVector)]
    pub fn version_vector(&self) -> Vec<u8> {
        self.inner.core().version_vector()
    }

    #[wasm_bindgen(js_name = exportSnapshot)]
    pub fn export_snapshot(&self) -> Result<Vec<u8>, JsValue> {
        self.inner
            .core()
            .export_snapshot()
            .map_err(crate::js_core_error)
    }

    #[wasm_bindgen(js_name = exportGcCheckpoint)]
    pub fn export_gc_checkpoint(&self) -> Result<Vec<u8>, JsValue> {
        self.inner
            .core()
            .export_gc_checkpoint()
            .map_err(crate::js_core_error)
    }
}

fn encode_update(update: graph_core::OutboundUpdate) -> Result<Vec<u8>, JsValue> {
    let message_id = ContentId::new(update.message_id).map_err(js_internal_error)?;
    encode(
        &Message::Update(Update {
            history_epoch: update.history_epoch,
            message_id,
            base_version_vector: update.base_version_vector,
            bytes: update.bytes,
        }),
        crate::SYNC_MAX_FRAME_BYTES,
    )
    .map_err(js_internal_error)
}
