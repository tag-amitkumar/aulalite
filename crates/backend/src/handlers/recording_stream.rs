// crates/backend/src/handlers/recording_stream.rs
//! `GET /v1/recordings/{id}/stream?token=…`: the only way a class recording's
//! bytes reach a browser.
//!
//! A `<video>` element cannot send the app's bearer token, so the recording
//! endpoint (`GET /v1/sessions/{id}/recording`) checks that the caller may watch
//! the class and only then hands out this URL, with a short-lived token bound to
//! that viewer and that one recording. The bytes are relayed from wherever the
//! recording lives (Google Drive, or the object store for older recordings) one
//! range at a time, so the stored file is never shared and no storage or Drive
//! URL ever leaves the server. Responses are `inline`, never cached, and carry
//! no download hint.

use std::time::Duration;

use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{routing, Router};
use uuid::Uuid;

use crate::services::google_drive::is_drive_bucket;
use crate::services::mediamtx::{JwtSigner, MediaMtxPermission, ViewerClaims};
use crate::AppState;

/// Lifetime of one stream URL. The replay asks for a fresh one well before it
/// lapses while paused, and immediately whenever a range is refused.
pub const STREAM_TOKEN_TTL: Duration = Duration::from_secs(15 * 60);

/// Permission a stream token carries. It is never `read`, so the token cannot
/// open a live MediaMTX path, and a live viewer token cannot open a recording.
const STREAM_ACTION: &str = "recording_playback";

pub fn routes() -> Router<AppState> {
    Router::new().route("/v1/recordings/{id}/stream", routing::get(stream))
}

/// The URL a viewer's `<video>` plays `recording_id` from.
pub fn stream_url(
    signer: &JwtSigner,
    api_origin: &str,
    user_id: Uuid,
    tenant_id: Uuid,
    recording_id: Uuid,
) -> String {
    let token = signer.mint_viewer_jwt(
        ViewerClaims {
            iss: "aulalite".into(),
            sub: user_id.to_string(),
            tnt: tenant_id.to_string(),
            mediamtx_permissions: vec![MediaMtxPermission {
                action: STREAM_ACTION.into(),
                path: recording_id.to_string(),
            }],
            exp: 0,
        },
        STREAM_TOKEN_TTL,
    );
    format!(
        "{}/v1/recordings/{recording_id}/stream?token={token}",
        api_origin.trim_end_matches('/')
    )
}

/// The viewer (user, tenant) a token was issued to, if it is valid now and
/// for exactly this recording.
fn verify_token(signer: &JwtSigner, token: &str, recording_id: Uuid) -> Option<(Uuid, Uuid)> {
    let claims = signer.verify_viewer_jwt(token).ok()?;
    let recording = recording_id.to_string();
    if !claims
        .mediamtx_permissions
        .iter()
        .any(|p| p.action == STREAM_ACTION && p.path == recording)
    {
        return None;
    }
    Some((claims.sub.parse().ok()?, claims.tnt.parse().ok()?))
}

/// Forward only a single, well-formed byte range (`bytes=a-b`, `bytes=a-`,
/// `bytes=-n`). Anything else is ignored and the whole file is served, which
/// RFC 9110 allows and every media element handles.
fn single_byte_range(value: &str) -> Option<&str> {
    let spec = value.trim().strip_prefix("bytes=")?;
    let (start, end) = spec.split_once('-')?;
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let ok = match (start, end) {
        ("", n) => digits(n),
        (a, "") => digits(a),
        (a, b) => digits(a) && digits(b),
    };
    ok.then_some(value.trim())
}

#[derive(serde::Deserialize)]
pub struct StreamQuery {
    token: Option<String>,
}

#[derive(sqlx::FromRow)]
struct StoredAsset {
    bucket: String,
    object_key: String,
    content_type: String,
}

async fn load_asset(
    pool: &sqlx::PgPool,
    user_id: Uuid,
    tenant_id: Uuid,
    recording_id: Uuid,
) -> sqlx::Result<Option<StoredAsset>> {
    // Under the viewer's own RLS context: a token for one tenant can never
    // reach another tenant's row.
    let mut tx = crate::db::begin_with_context(pool, user_id, Some(tenant_id)).await?;
    let asset = sqlx::query_as::<_, StoredAsset>(
        "SELECT fa.bucket, fa.object_key, fa.content_type
           FROM recordings r
           JOIN file_assets fa ON fa.id = r.file_asset_id
          WHERE r.id = $1
            AND r.tenant_id = $2
            AND r.processing_status = 'available'
            AND fa.status = 'available'",
    )
    .bind(recording_id)
    .bind(tenant_id)
    .fetch_optional(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(asset)
}

fn plain(status: StatusCode) -> Response {
    (
        status,
        [(header::CACHE_CONTROL, HeaderValue::from_static("no-store"))],
    )
        .into_response()
}

/// What either store returned, ready to relay.
struct Upstream {
    status: u16,
    content_length: Option<u64>,
    content_range: Option<String>,
    content_type: Option<String>,
    body: Body,
}

fn relay(upstream: Upstream, fallback_type: &str) -> Response {
    let status = StatusCode::from_u16(upstream.status).unwrap_or(StatusCode::BAD_GATEWAY);
    let mut response = Response::new(upstream.body);
    *response.status_mut() = status;
    let headers = response.headers_mut();
    let content_type = upstream
        .content_type
        .filter(|t| t.starts_with("video/") || t.starts_with("audio/"))
        .unwrap_or_else(|| fallback_type.to_string());
    if let Ok(value) = HeaderValue::from_str(&content_type) {
        headers.insert(header::CONTENT_TYPE, value);
    }
    if let Some(length) = upstream.content_length {
        headers.insert(header::CONTENT_LENGTH, HeaderValue::from(length));
    }
    if let Some(range) = upstream
        .content_range
        .and_then(|r| HeaderValue::from_str(&r).ok())
    {
        headers.insert(header::CONTENT_RANGE, range);
    }
    headers.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    // Watched in the page, never saved: no attachment hint, and nothing kept
    // in the browser cache or any shared cache on the way.
    headers.insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_static("inline"),
    );
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-store"),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    response
}

/// Relay a Drive media response chunk by chunk without buffering the file.
fn drive_body(resp: reqwest::Response) -> Body {
    let stream = futures_util::stream::unfold(Some(resp), |state| async move {
        let mut resp = state?;
        match resp.chunk().await {
            Ok(Some(bytes)) => Some((Ok(bytes), Some(resp))),
            Ok(None) => None,
            Err(e) => Some((Err(std::io::Error::other(e.without_url())), None)),
        }
    });
    Body::from_stream(stream)
}

async fn stream(
    State(s): State<AppState>,
    Path(recording_id): Path<Uuid>,
    Query(q): Query<StreamQuery>,
    headers: HeaderMap,
) -> Response {
    let Some((user_id, tenant_id)) = q
        .token
        .as_deref()
        .and_then(|token| verify_token(&s.jwt_signer, token, recording_id))
    else {
        return plain(StatusCode::UNAUTHORIZED);
    };
    let asset = match load_asset(&s.pool, user_id, tenant_id, recording_id).await {
        Ok(Some(asset)) => asset,
        Ok(None) => return plain(StatusCode::NOT_FOUND),
        Err(e) => {
            tracing::warn!(error = %e, %recording_id, "recording stream lookup failed");
            return plain(StatusCode::INTERNAL_SERVER_ERROR);
        }
    };
    let range = headers
        .get(header::RANGE)
        .and_then(|value| value.to_str().ok())
        .and_then(single_byte_range);

    let upstream = if is_drive_bucket(&asset.bucket) {
        let Some(drive) = s.recording_drive.as_ref() else {
            tracing::warn!(%recording_id, "recording is in Google Drive but Drive is not configured");
            return plain(StatusCode::SERVICE_UNAVAILABLE);
        };
        match drive.open_media(&asset.object_key, range).await {
            Ok(resp) => {
                let header_text = |name: header::HeaderName| {
                    resp.headers()
                        .get(name)
                        .and_then(|v| v.to_str().ok())
                        .map(str::to_string)
                };
                let content_range = header_text(header::CONTENT_RANGE);
                let content_type = header_text(header::CONTENT_TYPE);
                Upstream {
                    status: resp.status().as_u16(),
                    content_length: resp.content_length(),
                    content_range,
                    content_type,
                    body: drive_body(resp),
                }
            }
            Err(crate::services::google_drive::DriveError::NotFound) => {
                tracing::warn!(%recording_id, "recording file is missing from Google Drive");
                return plain(StatusCode::NOT_FOUND);
            }
            Err(e) => {
                tracing::warn!(error = %e, %recording_id, "recording stream from Google Drive failed");
                return plain(StatusCode::BAD_GATEWAY);
            }
        }
    } else {
        match s.storage.get_object_range(&asset.object_key, range).await {
            Ok(object) => Upstream {
                status: object.status,
                content_length: object.content_length,
                content_range: object.content_range,
                content_type: object.content_type,
                body: Body::from_stream(object.body),
            },
            Err(crate::storage::StorageError::NotFound(_)) => {
                tracing::warn!(%recording_id, "recording object is missing from storage");
                return plain(StatusCode::NOT_FOUND);
            }
            Err(e) => {
                tracing::warn!(error = %e, %recording_id, "recording stream from storage failed");
                return plain(StatusCode::BAD_GATEWAY);
            }
        }
    };
    relay(upstream, &asset.content_type)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stream_token_opens_only_its_own_recording() {
        let signer = JwtSigner::new_ephemeral();
        let (user, tenant, recording) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        let url = stream_url(
            &signer,
            "https://aula.example.test/",
            user,
            tenant,
            recording,
        );
        assert!(url.starts_with(&format!(
            "https://aula.example.test/v1/recordings/{recording}/stream?token="
        )));
        let token = url.split("token=").nth(1).unwrap();
        assert_eq!(
            verify_token(&signer, token, recording),
            Some((user, tenant))
        );
        assert_eq!(verify_token(&signer, token, Uuid::new_v4()), None);
        // Signed by another key (e.g. before a restart with an ephemeral key).
        assert_eq!(
            verify_token(&JwtSigner::new_ephemeral(), token, recording),
            None
        );
        assert_eq!(verify_token(&signer, "not-a-jwt", recording), None);
    }

    #[test]
    fn a_live_viewer_token_cannot_open_a_recording() {
        let signer = JwtSigner::new_ephemeral();
        let recording = Uuid::new_v4();
        let live = signer.mint_viewer_jwt(
            ViewerClaims {
                iss: "aulalite".into(),
                sub: Uuid::new_v4().to_string(),
                tnt: Uuid::new_v4().to_string(),
                mediamtx_permissions: vec![MediaMtxPermission {
                    action: "read".into(),
                    path: recording.to_string(),
                }],
                exp: 0,
            },
            Duration::from_secs(60),
        );
        assert_eq!(verify_token(&signer, &live, recording), None);
    }

    #[test]
    fn only_single_byte_ranges_are_forwarded() {
        assert_eq!(single_byte_range("bytes=0-"), Some("bytes=0-"));
        assert_eq!(single_byte_range("bytes=100-199"), Some("bytes=100-199"));
        assert_eq!(single_byte_range(" bytes=-500 "), Some("bytes=-500"));
        assert_eq!(single_byte_range("bytes=0-1,5-9"), None);
        assert_eq!(single_byte_range("items=0-1"), None);
        assert_eq!(single_byte_range("bytes=-"), None);
        assert_eq!(single_byte_range("bytes=a-b"), None);
    }

    #[tokio::test]
    async fn relayed_media_is_inline_uncached_and_rangeable() {
        let response = relay(
            Upstream {
                status: 206,
                content_length: Some(100),
                content_range: Some("bytes 0-99/1000".into()),
                content_type: Some("text/html".into()),
                body: Body::from(vec![0u8; 100]),
            },
            "video/mp4",
        );
        assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
        let h = response.headers();
        // A non-media type from upstream is never relayed as-is.
        assert_eq!(h[header::CONTENT_TYPE], "video/mp4");
        assert_eq!(h[header::CONTENT_RANGE], "bytes 0-99/1000");
        assert_eq!(h[header::CONTENT_LENGTH], "100");
        assert_eq!(h[header::ACCEPT_RANGES], "bytes");
        assert_eq!(h[header::CONTENT_DISPOSITION], "inline");
        assert_eq!(h[header::CACHE_CONTROL], "private, no-store");
        assert_eq!(h[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
    }
}
