use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::middleware;
use axum::routing::get;
use axum::Router;
use http_body_util::BodyExt;
use tower::ServiceExt;

mod fixtures;

use backend::auth::jwks::JwksCache;
use backend::auth::local_login::{LocalLoginConfig, LocalLoginProfile};
use backend::auth::middleware::{require_auth, AuthState};
use backend::auth::verify::Verifier;
use backend::handlers::dev_login::{routes as dev_login_routes, DevLoginState};

fn local_config(app_env: &str, enabled: bool) -> LocalLoginConfig {
    LocalLoginConfig::from_profiles(
        app_env,
        enabled,
        vec![
            LocalLoginProfile {
                name: "teacher".to_string(),
                token: "local-teacher-token".to_string(),
                password: "teacher-pass".to_string(),
                email: "local.teacher@example.test".to_string(),
                display_name: "Local Teacher".to_string(),
                firebase_uid: "local-login-local-teacher".to_string(),
            },
            LocalLoginProfile {
                name: "student".to_string(),
                token: "local-student-token".to_string(),
                password: "student-pass".to_string(),
                email: "local.student@example.test".to_string(),
                display_name: "Local Student".to_string(),
                firebase_uid: "local-login-local-student".to_string(),
            },
        ],
    )
}

async fn json_response(response: axum::response::Response) -> serde_json::Value {
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).unwrap()
}

#[tokio::test]
async fn dev_login_config_is_disabled_in_production_even_if_flag_is_true() {
    let pool = fixtures::pool().await;
    let app = dev_login_routes(DevLoginState {
        pool,
        config: local_config("production", true),
    });

    let response = app
        .oneshot(
            Request::builder()
                .uri("/v1/dev/login/config")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    let json = json_response(response).await;
    assert_eq!(json["enabled"], false);
}

#[tokio::test]
async fn local_dev_login_returns_token_when_enabled() {
    let pool = fixtures::pool().await;
    let app = dev_login_routes(DevLoginState {
        pool,
        config: local_config("local", true),
    });

    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/dev/login")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    let json = json_response(response).await;
    assert_eq!(json["id_token"], "local-teacher-token");
}

#[tokio::test]
async fn local_dev_login_returns_selected_student_profile_token_when_enabled() {
    let pool = fixtures::pool().await;
    let app = dev_login_routes(DevLoginState {
        pool,
        config: local_config("local", true),
    });

    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/dev/login")
                .header("content-type", "application/json")
                .body(Body::from(r#"{"profile":"student"}"#))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    let json = json_response(response).await;
    assert_eq!(json["id_token"], "local-student-token");
}

#[tokio::test]
async fn local_token_authenticates_me_through_real_middleware() {
    let pool = fixtures::pool().await;
    let config = local_config("local", true);
    let jwks = JwksCache::new("http://127.0.0.1:1/jwks", Duration::from_secs(3600));
    let verifier = Arc::new(Verifier::new(
        jwks,
        "elementors-206db",
        "https://securetoken.google.com/elementors-206db",
    ));
    let auth_state = AuthState {
        pool,
        verifier,
        local_login: config,
    };
    let app = Router::new()
        .route("/v1/me", get(backend::handlers::me::me))
        .layer(middleware::from_fn_with_state(auth_state, require_auth));

    let response = app
        .oneshot(
            Request::builder()
                .uri("/v1/me")
                .header("authorization", "Bearer local-teacher-token")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    let json = json_response(response).await;
    assert_eq!(json["firebase_uid"], "local-login-local-teacher");
    assert_eq!(json["email"], "local.teacher@example.test");
    assert_eq!(json["display_name"], "Local Teacher");
}

#[tokio::test]
async fn local_token_query_param_authenticates_through_real_middleware() {
    let pool = fixtures::pool().await;
    let config = local_config("local", true);
    let jwks = JwksCache::new("http://127.0.0.1:1/jwks", Duration::from_secs(3600));
    let verifier = Arc::new(Verifier::new(
        jwks,
        "elementors-206db",
        "https://securetoken.google.com/elementors-206db",
    ));
    let auth_state = AuthState {
        pool,
        verifier,
        local_login: config,
    };
    let app = Router::new()
        .route("/v1/me", get(backend::handlers::me::me))
        .layer(middleware::from_fn_with_state(auth_state, require_auth));

    let response = app
        .oneshot(
            Request::builder()
                .uri("/v1/me?access_token=local-teacher-token")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    let json = json_response(response).await;
    assert_eq!(json["firebase_uid"], "local-login-local-teacher");
}
