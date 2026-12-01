//! Effects and outcomes across the Wasm boundary. Scalars travel as JSON and
//! byte payloads as typed arrays, so large Bases are never JSON-encoded.

use crate::{js_internal_error, js_invalid_request};
use domain::CorePortError;
use graph_core::{
    AppendReceipt, CheckpointRecord, Effect, OutboxRecord, Outcome, QuarantineRecord, StoredState,
    SyncState, UpdateRecord,
};
use serde::Deserialize;
use serde_json::{Value, json};
use wasm_bindgen::prelude::*;

/// One storage effect for the TypeScript executor to perform.
#[wasm_bindgen]
pub struct WasmEffect {
    kind: &'static str,
    json: String,
    bytes: Vec<u8>,
    base: Vec<u8>,
    payloads: Vec<u8>,
    lengths: Vec<u32>,
}

#[wasm_bindgen]
impl WasmEffect {
    pub fn kind(&self) -> String {
        self.kind.to_owned()
    }
    pub fn json(&self) -> String {
        self.json.clone()
    }
    /// The update, checkpoint or quarantined record bytes.
    pub fn bytes(&self) -> Vec<u8> {
        self.bytes.clone()
    }
    /// The version vector an outbox entry or a replaced Base starts from.
    pub fn base(&self) -> Vec<u8> {
        self.base.clone()
    }
    /// Quarantined Tail records of a repair, laid end to end.
    pub fn payloads(&self) -> Vec<u8> {
        self.payloads.clone()
    }
    pub fn lengths(&self) -> Vec<u32> {
        self.lengths.clone()
    }
}

fn record_json(record: &QuarantineRecord) -> Value {
    json!({
        "export_handle": record.export_handle,
        "record_kind": record.record_kind,
        "local_sequence": record.local_sequence,
        "checksum": record.checksum,
        "reason": record.reason,
        "created_at": record.created_at,
    })
}

pub(crate) fn wasm_effect(effect: Effect) -> WasmEffect {
    let mut out = WasmEffect {
        kind: "",
        json: String::new(),
        bytes: Vec::new(),
        base: Vec::new(),
        payloads: Vec::new(),
        lengths: Vec::new(),
    };
    let value = match effect {
        Effect::ReadCheckpoints => {
            out.kind = "read_checkpoints";
            json!({})
        }
        Effect::ReadTail { after } => {
            out.kind = "read_tail";
            json!({ "after": after })
        }
        Effect::Quarantine(record) => {
            out.kind = "quarantine";
            let value = record_json(&record);
            out.bytes = record.bytes;
            value
        }
        Effect::RepairTail {
            checkpoint,
            valid_through,
            records,
            created_at,
        } => {
            out.kind = "repair_tail";
            out.bytes = checkpoint;
            let metas: Vec<_> = records.iter().map(record_json).collect();
            for record in records {
                out.lengths.push(record.bytes.len() as u32);
                out.payloads.extend(record.bytes);
            }
            json!({ "valid_through": valid_through, "created_at": created_at, "records": metas })
        }
        Effect::InstallCheckpoint {
            checkpoint,
            through,
            created_at,
        } => {
            out.kind = "install_checkpoint";
            out.bytes = checkpoint;
            json!({ "through": through, "created_at": created_at })
        }
        Effect::Append {
            update,
            created_at,
            outbox_base,
        } => {
            out.kind = "append";
            out.bytes = update;
            let outbox = outbox_base.is_some();
            out.base = outbox_base.unwrap_or_default();
            json!({ "created_at": created_at, "outbox": outbox })
        }
        Effect::ReadState => {
            out.kind = "read_state";
            json!({})
        }
        Effect::ReadOutbox { limit } => {
            out.kind = "read_outbox";
            json!({ "limit": limit })
        }
        Effect::Acknowledge { message_ids } => {
            out.kind = "acknowledge";
            json!({ "message_ids": message_ids })
        }
        Effect::ReadSyncState => {
            out.kind = "read_sync_state";
            json!({})
        }
        Effect::ReplaceHistory {
            checkpoint,
            history_epoch,
            base_version_vector,
            created_at,
        } => {
            out.kind = "replace_history";
            out.bytes = checkpoint;
            out.base = base_version_vector;
            json!({ "history_epoch": history_epoch, "created_at": created_at })
        }
    };
    out.json = value.to_string();
    out
}

fn parse<T: for<'a> Deserialize<'a>>(json: &str) -> Result<T, JsValue> {
    serde_json::from_str(json).map_err(js_invalid_request)
}

/// Splits payloads laid end to end.
fn split(payloads: &[u8], lengths: &[u32]) -> Result<Vec<Vec<u8>>, JsValue> {
    let mut rest = payloads;
    let mut parts = Vec::with_capacity(lengths.len());
    for &length in lengths {
        if rest.len() < length as usize {
            return Err(js_invalid_request("record lengths exceed payload bytes"));
        }
        let (part, tail) = rest.split_at(length as usize);
        parts.push(part.to_vec());
        rest = tail;
    }
    Ok(parts)
}

#[derive(Deserialize)]
struct StoredRecord {
    local_sequence: u64,
    checksum: String,
    created_at: String,
    #[serde(default)]
    schema_version: u32,
}

#[derive(Deserialize)]
struct StoredOutbox {
    message_id: String,
    base_version_vector: Vec<u8>,
}

#[derive(Deserialize)]
struct Appended {
    local_sequence: u64,
    checksum: String,
}

#[derive(Deserialize)]
struct State {
    compacted_through: u64,
    tail_count: u64,
    tail_bytes: u64,
    history_epoch: u64,
}

#[derive(Deserialize)]
struct Sync {
    server_base: bool,
    pending: u64,
}

/// Parses one outcome the executor reports, named by the effect it answers.
pub(crate) fn outcome(
    kind: &str,
    json: &str,
    payloads: &[u8],
    lengths: &[u32],
) -> Result<Outcome, JsValue> {
    Ok(match kind {
        "done" => Outcome::Done,
        "failed" => Outcome::Failed(parse::<CorePortError>(json)?),
        "checkpoints" | "tail" => {
            let records: Vec<StoredRecord> = parse(json)?;
            let parts = split(payloads, lengths)?;
            if parts.len() != records.len() {
                return Err(js_invalid_request("record count differs from payloads"));
            }
            let pairs = records.into_iter().zip(parts);
            if kind == "checkpoints" {
                Outcome::Checkpoints(
                    pairs
                        .map(|(record, bytes)| CheckpointRecord {
                            local_sequence: record.local_sequence,
                            schema_version: record.schema_version,
                            checksum: record.checksum,
                            bytes,
                            created_at: record.created_at,
                        })
                        .collect(),
                )
            } else {
                Outcome::Tail(
                    pairs
                        .map(|(record, bytes)| UpdateRecord {
                            local_sequence: record.local_sequence,
                            checksum: record.checksum,
                            bytes,
                            created_at: record.created_at,
                        })
                        .collect(),
                )
            }
        }
        "outbox" => {
            let records: Vec<StoredOutbox> = parse(json)?;
            let parts = split(payloads, lengths)?;
            if parts.len() != records.len() {
                return Err(js_invalid_request("record count differs from payloads"));
            }
            Outcome::Outbox(
                records
                    .into_iter()
                    .zip(parts)
                    .map(|(record, bytes)| OutboxRecord {
                        message_id: record.message_id,
                        base_version_vector: record.base_version_vector,
                        bytes,
                    })
                    .collect(),
            )
        }
        "appended" => {
            let appended: Appended = parse(json)?;
            Outcome::Appended(AppendReceipt {
                local_sequence: appended.local_sequence,
                checksum: appended.checksum,
            })
        }
        "state" => {
            let state: State = parse(json)?;
            Outcome::State(StoredState {
                compacted_through: state.compacted_through,
                tail_count: state.tail_count,
                tail_bytes: state.tail_bytes,
                history_epoch: state.history_epoch,
            })
        }
        "sync_state" => {
            let sync: Sync = parse(json)?;
            Outcome::SyncState(SyncState {
                server_base: sync.server_base,
                pending: sync.pending,
            })
        }
        "replaced" => Outcome::Replaced {
            through: parse::<u64>(json)?,
        },
        _ => return Err(js_internal_error(format!("unknown outcome {kind}"))),
    })
}
