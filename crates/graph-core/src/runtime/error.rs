use crate::CoreError;
use domain::{CorePortError, CorePortErrorCode};
use query::QueryError;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum RuntimeError {
    #[error(transparent)]
    Core(#[from] CoreError),
    #[error(transparent)]
    Query(#[from] QueryError),
    /// The stored Base and Tail do not form a graph this replica can open.
    #[error("stored graph cannot be recovered: {0}")]
    Recovery(CoreError),
    #[error("stored graph has checkpoints but none are valid")]
    NoValidCheckpoint,
    /// Refused because an applied update is not durable yet.
    #[error("{0}")]
    Dirty(&'static str),
    /// Storage failed, as the host classified it.
    #[error("{}", .0.message)]
    Storage(CorePortError),
    /// Retrying the pending update failed again; the update stays pending.
    #[error("{}", .0.message)]
    Unsaved(CorePortError),
    #[error("server history changed; local replica is preserved")]
    ResyncRequired,
    #[error("event capacity must be positive")]
    ZeroEventCapacity,
    /// The host broke the effect protocol, such as starting an operation
    /// before the last one completed.
    #[error("runtime protocol violated: {0}")]
    Protocol(&'static str),
}

impl RuntimeError {
    /// The CorePort error every adapter reports this failure as.
    pub fn port_error(&self) -> CorePortError {
        let (code, retryable) = match self {
            Self::Core(error) => (error.port_code(), false),
            Self::Query(error) => (query_code(error), false),
            Self::Recovery(CoreError::UnsupportedSchema(_)) => {
                (CorePortErrorCode::UnsupportedSchema, false)
            }
            Self::Recovery(_) | Self::NoValidCheckpoint => {
                (CorePortErrorCode::StorageCorrupt, false)
            }
            Self::Dirty(_) => (CorePortErrorCode::DirtyUnsaved, true),
            Self::Storage(error) | Self::Unsaved(error) => return error.clone(),
            Self::ResyncRequired => (CorePortErrorCode::ResyncRequired, false),
            Self::ZeroEventCapacity => (CorePortErrorCode::InvalidRequest, false),
            Self::Protocol(_) => (CorePortErrorCode::Internal, false),
        };
        CorePortError {
            code,
            message: self.to_string(),
            retryable,
        }
    }
}

/// An append that failed after the core applied its command. The command
/// stays applied and its bytes stay pending, so every cause except a full
/// disk, which has its own remedy, reads as one pending state.
pub(crate) fn unsaved(error: CorePortError) -> CorePortError {
    CorePortError {
        code: if error.code == CorePortErrorCode::StorageFull {
            CorePortErrorCode::StorageFull
        } else {
            CorePortErrorCode::DirtyUnsaved
        },
        ..error
    }
}

pub fn query_code(error: &QueryError) -> CorePortErrorCode {
    match error {
        QueryError::SourceBudget
        | QueryError::BindingBudget
        | QueryError::AlgebraBudget
        | QueryError::RowBudget
        | QueryError::ResultBudget => CorePortErrorCode::QueryBudgetExceeded,
        QueryError::Index(_) => CorePortErrorCode::Internal,
        _ => CorePortErrorCode::InvalidQuery,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unsaved_append_keeps_its_retryability_and_names_only_a_full_disk() {
        use CorePortErrorCode as Code;
        let cases = [
            (Code::StorageBusy, true, Code::DirtyUnsaved),
            (Code::StorageFull, true, Code::StorageFull),
            (Code::StorageCorrupt, false, Code::DirtyUnsaved),
            (Code::GraphNotOpen, false, Code::DirtyUnsaved),
            (Code::Internal, true, Code::DirtyUnsaved),
        ];
        for (code, retryable, expected) in cases {
            let mapped = unsaved(CorePortError {
                code,
                message: "write failed".to_owned(),
                retryable,
            });
            assert_eq!(mapped.code, expected);
            assert_eq!(mapped.retryable, retryable);
        }
    }
}
