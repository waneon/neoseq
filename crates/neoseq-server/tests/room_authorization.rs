mod support;

use domain::GraphId;
use neoseq_server::{GraphRole, RoomConfig, RoomError, StoreError};
use support::*;

#[tokio::test]
async fn a_viewer_update_is_refused_without_disturbing_the_room() {
    let fixture = fixture(RoomConfig::default());
    let graph_id = GraphId::new(GRAPH).unwrap();
    fixture.store.grant(&graph_id, PEER, GraphRole::Viewer);
    let mut owner = fixture
        .manager
        .open(&graph_id, "owner-1", OWNER, 0, &fixture.base_version)
        .await
        .unwrap()
        .connection;
    let mut owner_rx = owner.take_outbound();
    let mut viewer = fixture
        .manager
        .open(&graph_id, "viewer-1", PEER, 0, &fixture.base_version)
        .await
        .unwrap()
        .connection;
    let _viewer_rx = viewer.take_outbound();

    let (_, refused) = client_update(&fixture.snapshot, 3, "viewer-edit", "page-v", "V");
    assert!(matches!(
        fixture.manager.submit_update(&viewer, refused).await,
        Err(RoomError::Store(StoreError::ReadOnly))
    ));
    assert_eq!(fixture.store.update_count(&graph_id), 0);
    // The refusal is the viewer's alone: the owner's session is neither told
    // to resynchronize nor dropped from the room.
    assert!(receive(&mut owner_rx).await.is_none());

    let (_, update) = client_update(&fixture.snapshot, 2, "owner-edit", "page-o", "O");
    let update_id = update.message_id.clone();
    fixture.manager.submit_update(&owner, update).await.unwrap();
    assert_ack(&mut owner_rx, &update_id).await;
}
