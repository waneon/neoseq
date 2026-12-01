#[cfg(debug_assertions)]
use crate::FaultPoint;
use crate::{SqliteGraphRepository, SqliteRepositoryError};
use domain::{
    CORE_PORT_VERSION, CloseGraphRequest, CloseGraphResponse, CorePortError, CorePortErrorCode,
    ExecuteRequest, ExecuteResponse, GraphId, OpenGraphRequest, OpenGraphResponse, QueryRequestDto,
    QueryResponseDto, ReadOutlineRequest, ReadOutlineResponse, ReadRequest, ReadResponse,
    RecoveryDto, StorageCapabilitiesDto, SubscribeRequest, SubscribeResponse,
};
use graph_core::{
    Completion, GraphLocator, GraphRuntime, Recovery, RuntimeError, StoredReplica, run,
};
use query::AuthoredQueryRequest;
use std::collections::BTreeMap;
use std::path::PathBuf;

/// One open graph: the runtime decides, SQLite performs its effects.
struct NativeGraph {
    runtime: GraphRuntime,
    storage: SqliteGraphRepository,
}

impl NativeGraph {
    fn finish(&mut self) -> Result<Completion, CorePortError> {
        run(&mut self.runtime, &mut self.storage);
        self.runtime.finish().map_err(port_error_of)
    }
}

pub struct NativeCorePort {
    database_path: PathBuf,
    graphs: BTreeMap<String, NativeGraph>,
    event_capacity: usize,
    tick: u64,
}

impl NativeCorePort {
    pub fn new(database_path: impl Into<PathBuf>, event_capacity: usize) -> Self {
        Self {
            database_path: database_path.into(),
            graphs: BTreeMap::new(),
            event_capacity,
            tick: 0,
        }
    }

    pub fn open_graph(
        &mut self,
        request: OpenGraphRequest,
    ) -> Result<OpenGraphResponse, CorePortError> {
        if request.contract_version != CORE_PORT_VERSION {
            return Err(port_error(
                CorePortErrorCode::UnsupportedContract,
                "unsupported CorePort contract version",
                false,
            ));
        }
        if request.locator.repository_id != "local" {
            return Err(port_error(
                CorePortErrorCode::InvalidRequest,
                "the native adapter exposes only the local repository",
                false,
            ));
        }
        let graph_id = GraphId::new(&request.locator.graph_id).map_err(|error| {
            port_error(CorePortErrorCode::InvalidRequest, &error.to_string(), false)
        })?;
        let handle = format!("local:{}", graph_id.as_str());
        if self.graphs.contains_key(&handle) {
            return Err(port_error(
                CorePortErrorCode::GraphAlreadyOpen,
                "graph is already open in this CorePort",
                false,
            ));
        }
        let opened_at = self.now();
        let mut storage = SqliteGraphRepository::open(
            &self.database_path,
            GraphLocator {
                graph_id: graph_id.clone(),
            },
            &opened_at,
            request.peer_id,
        )
        .map_err(map_storage_error)?;
        let metadata = storage.metadata().map_err(map_storage_error)?;
        let mut recovery = Recovery::start(
            graph_id,
            StoredReplica {
                replica_id: metadata.replica_id,
                schema_version: metadata.schema_version,
            },
            self.now(),
        )
        .map_err(port_error_of)?;
        run(&mut recovery, &mut storage);
        let (runtime, recovery) = recovery
            .finish(self.event_capacity)
            .map_err(port_error_of)?;
        let summary = runtime.read_summary().map_err(port_error_of)?;
        let capabilities = storage.capabilities();
        self.graphs
            .insert(handle.clone(), NativeGraph { runtime, storage });
        Ok(OpenGraphResponse {
            graph_handle: handle,
            summary,
            capabilities: Some(StorageCapabilitiesDto {
                durable: capabilities.durable,
                persisted: capabilities.persisted,
                quota_bytes: capabilities.quota_bytes,
                usage_bytes: capabilities.usage_bytes,
            }),
            recovery: RecoveryDto {
                checkpoint_sequence: recovery.checkpoint_sequence,
                replayed_updates: recovery.replayed_updates as u32,
                quarantined_records: recovery.quarantined_records,
            },
        })
    }

    pub fn execute(&mut self, request: ExecuteRequest) -> Result<ExecuteResponse, CorePortError> {
        if request.timeout_ms == 0 {
            return Err(port_error(
                CorePortErrorCode::CommandTimeout,
                "command deadline elapsed before dispatch",
                true,
            ));
        }
        let now = self.now();
        let graph = self.graph_mut(&request.graph_handle)?;
        let executed = graph
            .runtime
            .execute(request.command, &now)
            .map_err(port_error_of)?;
        let Completion::Saved(save_status) = graph.finish()? else {
            return Err(unexpected_completion());
        };
        Ok(ExecuteResponse {
            result: executed.result,
            changes: executed.changes,
            save_status,
        })
    }

    pub fn read(&mut self, request: ReadRequest) -> Result<ReadResponse, CorePortError> {
        let summary = self
            .graph_mut(&request.graph_handle)?
            .runtime
            .read_summary()
            .map_err(port_error_of)?;
        Ok(ReadResponse { summary })
    }

    pub fn read_outline(
        &mut self,
        request: ReadOutlineRequest,
    ) -> Result<ReadOutlineResponse, CorePortError> {
        let outline = self
            .graph_mut(&request.graph_handle)?
            .runtime
            .read_outline(&request.owner)
            .map_err(port_error_of)?;
        Ok(ReadOutlineResponse { outline })
    }

    pub fn query(&mut self, request: QueryRequestDto) -> Result<QueryResponseDto, CorePortError> {
        let query: AuthoredQueryRequest =
            serde_json::from_value(request.query).map_err(map_json_error)?;
        let result = self
            .graph_mut(&request.graph_handle)?
            .runtime
            .query_authored(query)
            .map_err(port_error_of)?;
        Ok(QueryResponseDto {
            result: serde_json::to_value(result).map_err(map_json_error)?,
        })
    }

    pub fn subscribe(
        &mut self,
        request: SubscribeRequest,
    ) -> Result<SubscribeResponse, CorePortError> {
        Ok(self
            .graph_mut(&request.graph_handle)?
            .runtime
            .subscribe(request.after_cursor))
    }

    pub fn close_graph(
        &mut self,
        request: CloseGraphRequest,
    ) -> Result<CloseGraphResponse, CorePortError> {
        let now = self.now();
        let graph = self.graph_mut(&request.graph_handle)?;
        graph.runtime.close(&now).map_err(port_error_of)?;
        graph.finish()?;
        self.graphs.remove(&request.graph_handle);
        Ok(CloseGraphResponse { closed: true })
    }

    #[cfg(debug_assertions)]
    pub fn inject_fault(
        &mut self,
        graph_handle: &str,
        fault: FaultPoint,
    ) -> Result<(), CorePortError> {
        self.graph_mut(graph_handle)?.storage.inject_once(fault);
        Ok(())
    }

    pub fn retry_pending(&mut self, graph_handle: &str) -> Result<(), CorePortError> {
        let graph = self.graph_mut(graph_handle)?;
        graph.runtime.retry_pending().map_err(port_error_of)?;
        graph.finish().map(drop)
    }

    fn graph_mut(&mut self, handle: &str) -> Result<&mut NativeGraph, CorePortError> {
        self.graphs.get_mut(handle).ok_or_else(graph_not_open)
    }

    fn now(&mut self) -> String {
        let value = format!("2026-08-03T12:30:{:02}Z", self.tick % 60);
        self.tick += 1;
        value
    }
}

fn graph_not_open() -> CorePortError {
    port_error(
        CorePortErrorCode::GraphNotOpen,
        "graph handle is not open",
        false,
    )
}

fn unexpected_completion() -> CorePortError {
    port_error(
        CorePortErrorCode::Internal,
        "the runtime finished a different operation",
        false,
    )
}

fn port_error_of(error: RuntimeError) -> CorePortError {
    error.port_error()
}

fn map_storage_error(error: SqliteRepositoryError) -> CorePortError {
    error.port_error()
}

fn map_json_error(error: serde_json::Error) -> CorePortError {
    port_error(CorePortErrorCode::InvalidRequest, &error.to_string(), false)
}

fn port_error(code: CorePortErrorCode, message: &str, retryable: bool) -> CorePortError {
    CorePortError {
        code,
        message: message.to_owned(),
        retryable,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn named_command_rejections_have_stable_codes() {
        let page_id = domain::PageId::new("page").unwrap();
        let tag_id = domain::TagId::new("tag").unwrap();
        let cases = [
            (
                graph_core::CoreError::PageNameConflict {
                    name: "Same".to_owned(),
                    existing: page_id,
                },
                CorePortErrorCode::PageNameConflict,
            ),
            (
                graph_core::CoreError::TagNameConflict {
                    name: "Same".to_owned(),
                    existing: tag_id,
                },
                CorePortErrorCode::TagNameConflict,
            ),
            (
                graph_core::CoreError::FirstSiblingIndent,
                CorePortErrorCode::FirstSiblingIndent,
            ),
            (
                graph_core::CoreError::RootBlockOutdent,
                CorePortErrorCode::RootBlockOutdent,
            ),
        ];

        for (error, expected) in cases {
            let mapped = port_error_of(RuntimeError::Core(error));
            assert_eq!(mapped.code, expected);
            assert!(!mapped.retryable);
        }
    }

    #[test]
    fn storage_failures_keep_their_retryability() {
        let cases = [
            (
                SqliteRepositoryError::Busy,
                CorePortErrorCode::StorageBusy,
                true,
            ),
            (
                SqliteRepositoryError::DiskFull,
                CorePortErrorCode::StorageFull,
                true,
            ),
            (
                SqliteRepositoryError::Corrupt("bad page".to_owned()),
                CorePortErrorCode::StorageCorrupt,
                false,
            ),
            (
                SqliteRepositoryError::NotFound,
                CorePortErrorCode::GraphNotOpen,
                false,
            ),
            (
                SqliteRepositoryError::Sqlite("io".to_owned()),
                CorePortErrorCode::Internal,
                true,
            ),
        ];
        for (error, code, retryable) in cases {
            let mapped = map_storage_error(error);
            assert_eq!(mapped.code, code);
            assert_eq!(mapped.retryable, retryable);
        }
    }
}
