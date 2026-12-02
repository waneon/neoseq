mod support;

use axum::{body::Body, http::Request};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use neoseq_server::{AppState, Metrics, RoomConfig, router};
use std::{sync::Arc, time::Duration};
use support::*;
use sync_protocol::SUBPROTOCOL;
use tokio_tungstenite::{
    connect_async,
    tungstenite::{Error as WsError, client::IntoClientRequest, http::HeaderValue},
};
use tower::ServiceExt;

fn app() -> axum::Router {
    let fixture = fixture(RoomConfig::default());
    router(AppState::new(
        fixture.store,
        Arc::new(TestIdentity),
        Arc::new(Metrics::default()),
        RoomConfig::default(),
        32,
        Duration::from_secs(60),
    ))
}

async fn status(app: &axum::Router, method: &str, path: &str, token: Option<&str>) -> u16 {
    let mut request = Request::builder()
        .method(method)
        .uri(path)
        .header("content-type", "application/json");
    if let Some(token) = token {
        request = request.header("authorization", format!("Bearer {token}"));
    }
    app.clone()
        .oneshot(request.body(Body::from("not json")).unwrap())
        .await
        .unwrap()
        .status()
        .as_u16()
}

#[tokio::test]
async fn credentials_are_checked_before_the_request_body() {
    let app = app();
    let member = format!("/v1/graphs/{GRAPH}/members/{PEER_USERNAME}");
    for (method, path) in [
        ("POST", "/v1/graphs"),
        ("PUT", member.as_str()),
        ("PUT", "/v1/auth/password"),
        ("POST", "/v1/admin/accounts"),
    ] {
        assert_eq!(
            status(&app, method, path, None).await,
            401,
            "{method} {path}"
        );
        assert_eq!(
            status(&app, method, path, Some("revoked")).await,
            401,
            "{method} {path}"
        );
    }
    assert_eq!(status(&app, "PUT", &member, Some(PEER_TOKEN)).await, 403);
}

#[tokio::test]
async fn an_admin_session_is_refused_alike_by_the_graph_api_and_live_sync() {
    let app = app();
    assert_eq!(
        status(&app, "GET", "/v1/graphs", Some(ADMIN_TOKEN)).await,
        403
    );

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let mut request = format!("ws://{address}/v1/sync")
        .into_client_request()
        .unwrap();
    request.headers_mut().insert(
        "sec-websocket-protocol",
        HeaderValue::from_str(&format!(
            "{SUBPROTOCOL}, neoseq.auth.{}",
            URL_SAFE_NO_PAD.encode(ADMIN_TOKEN)
        ))
        .unwrap(),
    );
    match connect_async(request).await {
        Err(WsError::Http(response)) => assert_eq!(response.status().as_u16(), 403),
        other => panic!("expected a refused upgrade, got {other:?}"),
    }
    server.abort();
}
