//! The graph catalog: listing, creating, importing, and deleting graphs.

use super::{
    AppState,
    authz::{Administer, ClientSession, GraphAccess},
    error::{ApiError, ApiResult},
};
use crate::{
    access::{GraphRole, GraphStatus},
    identity::Principal,
    store::{CreateGraphOutcome, NewGraph},
};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Multipart, State},
    http::StatusCode,
    response::IntoResponse,
    routing::{delete, get, post},
};
use domain::GraphId;
use graph_core::server::ServerGraph;
use serde::{Deserialize, Serialize};
use sync_protocol::DEFAULT_MAX_GRAPH_BYTES;

const GRAPH_BYTE_QUOTA: u64 = DEFAULT_MAX_GRAPH_BYTES as u64;
const MAX_SEEDED_GRAPH_BODY: usize = GRAPH_BYTE_QUOTA as usize + 64 * 1024;
const SERVER_GRAPH_PEER_ID: u64 = u64::MAX - 2;
const MAX_GRAPH_NAME_CHARS: usize = 160;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/graphs", get(list_graphs).post(create_graph))
        .route("/v1/graphs/{graph_id}", delete(delete_graph))
        .route(
            "/v1/graphs/import",
            post(import_graph).layer(DefaultBodyLimit::max(MAX_SEEDED_GRAPH_BODY)),
        )
}

#[derive(Serialize)]
struct GraphResponse {
    graph_id: GraphId,
    display_name: String,
    created_at: String,
    updated_at: String,
    role: GraphRole,
    status: GraphStatus,
    membership_version: u64,
}

#[derive(Serialize)]
struct GraphsResponse {
    graphs: Vec<GraphResponse>,
}

#[derive(Deserialize)]
struct CreateGraphRequest {
    graph_id: String,
    #[serde(default = "default_graph_name")]
    name: String,
}

fn default_graph_name() -> String {
    "Untitled".to_owned()
}

#[derive(Serialize)]
struct CreatedGraphResponse {
    graph_id: GraphId,
    history_epoch: u64,
    checkpoint_checksum: String,
}

/// The identity a new graph is requested under, validated once for both the
/// empty and the seeded creation path.
struct GraphIdentity {
    graph_id: GraphId,
    display_name: String,
}

impl GraphIdentity {
    fn parse(graph_id: &str, name: &str) -> ApiResult<Self> {
        let graph_id =
            GraphId::new(graph_id).map_err(|_| ApiError::bad_request("invalid graph id\n"))?;
        let display_name = name.trim();
        if display_name.is_empty()
            || display_name.chars().count() > MAX_GRAPH_NAME_CHARS
            || display_name.chars().any(char::is_control)
        {
            return Err(ApiError::bad_request("invalid graph name\n"));
        }
        Ok(Self {
            graph_id,
            display_name: display_name.to_owned(),
        })
    }

    /// Stores the graph with its first checkpoint. An exact retry answers 200
    /// with the same body; a differing graph under the same ID is a conflict.
    async fn create(
        self,
        state: &AppState,
        owner: &Principal,
        checkpoint: &[u8],
        checkpoint_checksum: String,
        version_vector: &[u8],
    ) -> ApiResult {
        let outcome = state
            .store
            .create_graph(NewGraph {
                graph_id: &self.graph_id,
                display_name: &self.display_name,
                owner_account_id: &owner.id,
                schema_version: graph_core::SCHEMA_VERSION,
                byte_quota: GRAPH_BYTE_QUOTA,
                snapshot: checkpoint,
                version_vector,
            })
            .await?;
        let status = match outcome {
            CreateGraphOutcome::Created => StatusCode::CREATED,
            CreateGraphOutcome::Existing => StatusCode::OK,
        };
        Ok((
            status,
            Json(CreatedGraphResponse {
                graph_id: self.graph_id,
                history_epoch: 0,
                checkpoint_checksum,
            }),
        )
            .into_response())
    }
}

async fn list_graphs(
    State(state): State<AppState>,
    ClientSession(principal): ClientSession,
) -> ApiResult {
    let graphs = state.store.list_graphs(&principal.id).await?;
    Ok(Json(GraphsResponse {
        graphs: graphs
            .into_iter()
            .map(|graph| GraphResponse {
                graph_id: graph.graph_id,
                display_name: graph.display_name,
                created_at: graph.created_at,
                updated_at: graph.updated_at,
                role: graph.role,
                status: graph.status,
                membership_version: graph.membership_version,
            })
            .collect(),
    })
    .into_response())
}

async fn create_graph(
    State(state): State<AppState>,
    ClientSession(principal): ClientSession,
    Json(request): Json<CreateGraphRequest>,
) -> ApiResult {
    let identity = GraphIdentity::parse(&request.graph_id, &request.name)?;
    let graph = ServerGraph::new(
        identity.graph_id.clone(),
        SERVER_GRAPH_PEER_ID,
        "server:create",
    )
    .map_err(|_| ApiError::bad_request("invalid graph id\n"))?;
    let snapshot = graph
        .export_snapshot()
        .map_err(|_| ApiError::status(StatusCode::INTERNAL_SERVER_ERROR))?;
    let checksum = graph_core::checksum(&snapshot);
    identity
        .create(
            &state,
            &principal,
            &snapshot,
            checksum,
            &graph.version_vector(),
        )
        .await
}

struct ImportRequest {
    graph_id: String,
    name: String,
    checkpoint_checksum: String,
    checkpoint: Vec<u8>,
}

async fn import_graph(
    State(state): State<AppState>,
    ClientSession(principal): ClientSession,
    multipart: Multipart,
) -> ApiResult {
    let request = read_import_request(multipart).await?;
    let identity = GraphIdentity::parse(&request.graph_id, &request.name)?;
    if request.checkpoint.len() > state.rooms.limits().max_decompressed_bytes as usize {
        return Err(ApiError::message(
            StatusCode::PAYLOAD_TOO_LARGE,
            "graph checkpoint is too large\n",
        ));
    }
    let checksum = graph_core::checksum(&request.checkpoint);
    if checksum != request.checkpoint_checksum {
        return Err(ApiError::bad_request(
            "graph checkpoint checksum mismatch\n",
        ));
    }
    let checkpoint = request.checkpoint;
    let graph_id = identity.graph_id.clone();
    let validated = tokio::task::spawn_blocking(move || {
        ServerGraph::from_checkpoint(graph_id, SERVER_GRAPH_PEER_ID, &checkpoint)
            .map(|graph| (checkpoint, graph.version_vector()))
    })
    .await;
    let (checkpoint, version_vector) = match validated {
        Ok(Ok(validated)) => validated,
        Ok(Err(_)) => return Err(ApiError::bad_request("invalid graph checkpoint\n")),
        Err(_) => return Err(ApiError::status(StatusCode::INTERNAL_SERVER_ERROR)),
    };
    identity
        .create(&state, &principal, &checkpoint, checksum, &version_vector)
        .await
}

async fn read_import_request(mut multipart: Multipart) -> ApiResult<ImportRequest> {
    let invalid_body = || ApiError::bad_request("invalid graph import body\n");
    let mut graph_id = None;
    let mut name = None;
    let mut checkpoint_checksum = None;
    let mut checkpoint = None;
    while let Some(field) = multipart.next_field().await.map_err(|_| invalid_body())? {
        match field.name() {
            Some("graph_id") if graph_id.is_none() => {
                graph_id = Some(field.text().await.map_err(|_| invalid_body())?);
            }
            Some("name") if name.is_none() => {
                name = Some(field.text().await.map_err(|_| invalid_body())?);
            }
            Some("checkpoint_checksum") if checkpoint_checksum.is_none() => {
                checkpoint_checksum = Some(field.text().await.map_err(|_| invalid_body())?);
            }
            Some("checkpoint") if checkpoint.is_none() => {
                checkpoint = Some(field.bytes().await.map_err(|_| invalid_body())?.to_vec());
            }
            _ => return Err(invalid_body()),
        }
    }
    match (graph_id, name, checkpoint_checksum, checkpoint) {
        (Some(graph_id), Some(name), Some(checkpoint_checksum), Some(checkpoint))
            if !checkpoint.is_empty() =>
        {
            Ok(ImportRequest {
                graph_id,
                name,
                checkpoint_checksum,
                checkpoint,
            })
        }
        _ => Err(ApiError::bad_request("incomplete graph import body\n")),
    }
}

/// The store rechecks ownership in the deleting transaction; the extractor's
/// check answers outsiders before any work is done.
async fn delete_graph(State(state): State<AppState>, access: GraphAccess<Administer>) -> ApiResult {
    state
        .store
        .delete_graph(&access.graph_id, &access.principal.id)
        .await?;
    state.rooms.revoke_graph(&access.graph_id).await;
    Ok(StatusCode::NO_CONTENT.into_response())
}
