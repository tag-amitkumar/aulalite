// crates/backend/src/main.rs
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use backend::auth::jwks::JwksCache;
use backend::auth::local_login::LocalLoginConfig;
use backend::auth::verify::Verifier;
use backend::AppState;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .json()
        .init();

    let pool = backend::db::pool_from_env().await?;
    backend::db::run_migrations(&pool).await?;

    // Resolve the runtime environment up front (fail-safe allowlist: anything
    // not explicitly local/dev/test/ci is treated as production). Used by the
    // RLS gate below and the secret/mock fallbacks further down.
    let app_env = std::env::var("APP_ENV").unwrap_or_else(|_| "production".into());
    let is_production = backend::auth::local_login::is_production(&app_env);
    tracing::info!(%app_env, is_production, "resolved runtime environment");

    // RLS only enforces when the DB connection role does NOT bypass it. In
    // production, refuse to boot with a bypassing role — otherwise the
    // FORCE ROW LEVEL SECURITY policies are no-ops and tenant isolation rests
    // solely on application-layer checks. An operator can explicitly accept the
    // risk with ALLOW_RLS_BYPASS=true (e.g. during a phased role cutover).
    let rls_bypassed = backend::db::warn_if_bypassing_rls(&pool)
        .await
        .unwrap_or(false);
    if is_production && rls_bypassed {
        let allow_bypass = std::env::var("ALLOW_RLS_BYPASS")
            .map(|v| {
                matches!(
                    v.trim().to_ascii_lowercase().as_str(),
                    "1" | "true" | "yes" | "on"
                )
            })
            .unwrap_or(false);
        if allow_bypass {
            tracing::error!(
                "Production is connected to Postgres with a role that BYPASSES Row Level \
                 Security (ALLOW_RLS_BYPASS=true). Per-tenant isolation depends SOLELY on \
                 application-layer checks. Switch DATABASE_URL to the non-superuser \
                 `aulalite_app` role (migration 20260517000020_app_role.sql) to enforce RLS."
            );
        } else {
            anyhow::bail!(
                "Refusing to start in production: the Postgres connection role bypasses Row \
                 Level Security, so the tenant_isolation policies are no-ops and isolation \
                 relies on app-layer checks alone. Switch DATABASE_URL to the `aulalite_app` \
                 role (migration 20260517000020_app_role.sql), or set ALLOW_RLS_BYPASS=true to \
                 explicitly accept running without database-enforced isolation."
            );
        }
    }

    let project_id = std::env::var("FIREBASE_PROJECT_ID")?;
    let issuer = std::env::var("FIREBASE_TOKEN_ISSUER")?;
    let jwks_url = std::env::var("FIREBASE_JWKS_URL")?;
    let jwks = JwksCache::new(jwks_url, Duration::from_secs(3600));
    let verifier = Arc::new(Verifier::new(jwks, project_id, issuer));

    let firebase_web_api_key = std::env::var("FIREBASE_WEB_API_KEY")?;
    let app_origin = std::env::var("APP_ORIGIN")?;
    let email_link_sender: Arc<dyn backend::services::invitations::EmailLinkSender> = Arc::new(
        backend::services::invitations::FirebaseEmailLinkSender::new(firebase_web_api_key),
    );

    let s3_endpoint_url = std::env::var("S3_ENDPOINT_URL")?;
    let s3_region = std::env::var("S3_REGION")?;
    let bucket_name = std::env::var("S3_BUCKET")?;
    let aws_access_key_id = std::env::var("AWS_ACCESS_KEY_ID")?;
    let aws_secret_access_key = std::env::var("AWS_SECRET_ACCESS_KEY")?;

    // In production, refuse to boot with the shipped default object-store
    // credentials. AWS_ACCESS_KEY_ID / AWS_SECRET_ACCESS_KEY double as RustFS's
    // root credentials (see docker-compose.yml), so leaving the .env.example
    // defaults (`aulalite` / `changeme123`) in place would expose the object
    // store. Mirrors the JWT / MediaMTX / Stripe production guards.
    if is_production
        && (aws_access_key_id.trim().is_empty()
            || aws_access_key_id.trim() == "aulalite"
            || aws_secret_access_key.trim().is_empty()
            || aws_secret_access_key.trim() == "changeme123")
    {
        anyhow::bail!(
            "AWS_ACCESS_KEY_ID / AWS_SECRET_ACCESS_KEY must be set to non-default \
             values in production (these are also RustFS's root credentials)"
        );
    }

    let storage: Arc<dyn backend::storage::S3Client> = Arc::new(
        backend::storage::object_store::S3CompatClient::new(
            backend::storage::object_store::S3CompatConfig {
                endpoint_url: s3_endpoint_url,
                region: s3_region,
                bucket: bucket_name.clone(),
                access_key_id: aws_access_key_id,
                secret_access_key: aws_secret_access_key,
            },
        ),
    );
    // The object store (RustFS) may not accept connections the instant the
    // backend starts — `docker compose` gates this service on `service_started`,
    // not a healthcheck — so retry bucket bootstrap with a fixed backoff rather
    // than crashing on a cold `up`. ~60s total (30 × 2s) before giving up.
    {
        let mut attempt: u32 = 0;
        loop {
            match storage.ensure_bucket(&bucket_name).await {
                Ok(()) => break,
                Err(e) if attempt < 30 => {
                    attempt += 1;
                    tracing::warn!(
                        ?e,
                        attempt,
                        "object storage not ready; retrying bucket bootstrap in 2s"
                    );
                    tokio::time::sleep(Duration::from_secs(2)).await;
                }
                Err(e) => return Err(e.into()),
            }
        }
    }
    tracing::info!(%bucket_name, "object storage bucket ready");

    let mediamtx_http_url =
        std::env::var("MEDIAMTX_HTTP_URL").unwrap_or_else(|_| "http://mediamtx:9997".into());
    let mediamtx_public_webrtc_url = std::env::var("MEDIAMTX_PUBLIC_WEBRTC_URL")
        .unwrap_or_else(|_| "http://localhost:8889".into());
    let mediamtx_public_hls_url =
        std::env::var("MEDIAMTX_PUBLIC_HLS_URL").unwrap_or_else(|_| "http://localhost:8888".into());
    let mediamtx: Arc<dyn backend::services::mediamtx::MediaMtxClient> = Arc::new(
        backend::services::mediamtx::HttpMediaMtxClient::new(mediamtx_http_url),
    );
    let jwt_signer = match std::env::var("JWT_RS256_PRIVATE_KEY_PEM") {
        Ok(pem) if !pem.trim().is_empty() => {
            Arc::new(backend::services::mediamtx::JwtSigner::from_pem(&pem)?)
        }
        _ if is_production => {
            anyhow::bail!(
                "JWT_RS256_PRIVATE_KEY_PEM must be set in production; refusing to start with ephemeral viewer-JWT keypair"
            );
        }
        _ => {
            tracing::warn!(
                "JWT_RS256_PRIVATE_KEY_PEM unset; generating ephemeral keypair. \
                 Viewer JWTs (live + recorded video) become invalid on next restart, \
                 so any in-flight playback session will fail. NON-PRODUCTION ONLY — \
                 set a persistent PEM in any environment that needs token continuity \
                 across restarts."
            );
            Arc::new(backend::services::mediamtx::JwtSigner::new_ephemeral())
        }
    };

    // MediaMTX → backend shared-secret. The auth-publish callback always
    // requires the header `X-MediaMTX-Auth-Shared` or query `?shared=` to
    // match this secret. Reject the well-known default `changeme-…` value.
    //
    // - In production: missing/default secret is a hard error.
    // - Outside production: missing/default secret triggers an in-process
    //   random secret. The auth check is then enforced as in prod, but
    //   the secret rotates on every restart, so operators must keep
    //   MediaMTX's `serverApiKey` in sync (or set MEDIAMTX_AUTH_SHARED_HEADER
    //   explicitly for stable local runs).
    let mediamtx_auth_shared_secret: Option<String> = match std::env::var("MEDIAMTX_AUTH_SHARED_HEADER")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty() && s != "changeme-mediamtx-auth-shared-secret")
    {
        Some(s) => Some(s),
        None if is_production => {
            anyhow::bail!(
                "MEDIAMTX_AUTH_SHARED_HEADER must be set to a non-default value in production"
            );
        }
        None => {
            use base64::Engine;
            use rand::RngCore;
            let mut buf = [0u8; 24];
            rand::thread_rng().fill_bytes(&mut buf);
            let generated = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(buf);
            tracing::warn!(
                "MEDIAMTX_AUTH_SHARED_HEADER unset/default; generated an ephemeral \
                 random secret for this process. MediaMTX must be configured with \
                 the same value (set MEDIAMTX_AUTH_SHARED_HEADER for a stable secret). \
                 NON-PRODUCTION ONLY."
            );
            Some(generated)
        }
    };

    // Stripe billing. Mirrors the JWT_RS256 / MEDIAMTX_AUTH_SHARED_HEADER
    // idiom: in production a missing secret key is a hard error; outside
    // production we fall back to the MockStripeClient so billing compiles and
    // runs without live Stripe keys. The webhook signing secret is likewise
    // required in production and left None (with a warn) otherwise.
    let stripe: Arc<dyn backend::services::billing::StripeClient> =
        match std::env::var("STRIPE_SECRET_KEY") {
            Ok(key) if !key.trim().is_empty() => {
                Arc::new(backend::services::billing::HttpStripeClient::new(key))
            }
            _ if is_production => {
                anyhow::bail!(
                    "STRIPE_SECRET_KEY must be set in production; refusing to start without a live Stripe client"
                );
            }
            _ => {
                tracing::warn!(
                    "STRIPE_SECRET_KEY unset; using MockStripeClient. Checkout/customer \
                     calls return deterministic fakes. NON-PRODUCTION ONLY."
                );
                Arc::new(backend::services::billing::MockStripeClient::new())
            }
        };

    let stripe_webhook_secret: Option<String> = match std::env::var("STRIPE_WEBHOOK_SECRET")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
    {
        Some(s) => Some(s),
        None if is_production => {
            anyhow::bail!(
                "STRIPE_WEBHOOK_SECRET must be set in production; refusing to start without a webhook signing secret"
            );
        }
        None => {
            tracing::warn!(
                "STRIPE_WEBHOOK_SECRET unset; webhook signature verification is unconfigured. \
                 NON-PRODUCTION ONLY."
            );
            None
        }
    };

    // Checkout success/cancel URLs. Prefer explicit env; otherwise derive from
    // APP_ORIGIN so a single origin var is enough for local/dev runs.
    let stripe_success_url = std::env::var("STRIPE_SUCCESS_URL")
        .unwrap_or_else(|_| format!("{}/app/admin/billing?status=success", app_origin));
    let stripe_cancel_url = std::env::var("STRIPE_CANCEL_URL")
        .unwrap_or_else(|_| format!("{}/app/admin/billing?status=cancel", app_origin));
    tracing::debug!(%stripe_success_url, %stripe_cancel_url, "stripe checkout return urls configured");

    // Notification email sender (Resend). Mirrors the Stripe idiom: in
    // production a missing provider key is, per the MVP spec, a WARN-not-fail —
    // notifications are best-effort and the platform must still boot — so we
    // fall back to the MockEmailNotifier in every environment lacking a key.
    // The email channel then no-ops (logs) until RESEND_API_KEY is set.
    let email_notifier: Arc<dyn backend::services::notifications::EmailNotifier> =
        match std::env::var("RESEND_API_KEY") {
            Ok(key) if !key.trim().is_empty() => {
                let from = std::env::var("RESEND_FROM")
                    .unwrap_or_else(|_| "AulaLite <notifications@aulalite.app>".into());
                Arc::new(backend::services::notifications::ResendEmailNotifier::new(
                    key, from,
                ))
            }
            _ if is_production => {
                tracing::warn!(
                    "RESEND_API_KEY unset in production; using MockEmailNotifier. \
                     Email notifications will be logged-only until a key is configured. \
                     (MVP: email is best-effort; not a hard boot failure.)"
                );
                Arc::new(backend::services::notifications::mock::MockEmailNotifier::new())
            }
            _ => {
                tracing::warn!(
                    "RESEND_API_KEY unset; using MockEmailNotifier. Email notifications \
                     are logged-only. NON-PRODUCTION ONLY."
                );
                Arc::new(backend::services::notifications::mock::MockEmailNotifier::new())
            }
        };

    // Notification push sender (FCM HTTP v1). Push is SCAFFOLDING for the MVP
    // (OAuth2 token minting from the service account is not yet implemented), so
    // a missing FCM_PROJECT_ID never fails boot: outside prod we inject the
    // MockPushSender; with FCM_PROJECT_ID set we build the FcmPushSender, which
    // is a best-effort stub that no-ops (returns NotConfigured) without an
    // access token (FCM_ACCESS_TOKEN).
    let push_sender: Arc<dyn backend::services::notifications::PushSender> =
        match std::env::var("FCM_PROJECT_ID") {
            Ok(project_id) if !project_id.trim().is_empty() => {
                let access_token = std::env::var("FCM_ACCESS_TOKEN")
                    .ok()
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty());
                if access_token.is_none() {
                    tracing::warn!(
                        "FCM_PROJECT_ID set but FCM_ACCESS_TOKEN unset; FcmPushSender is \
                         scaffolding and will skip push sends until token minting is wired."
                    );
                }
                Arc::new(backend::services::notifications::FcmPushSender::new(
                    project_id,
                    access_token,
                ))
            }
            _ => {
                tracing::warn!(
                    "FCM_PROJECT_ID unset; using MockPushSender. Push notifications are \
                     logged-only. Push is MVP scaffolding."
                );
                Arc::new(backend::services::notifications::mock::MockPushSender::new())
            }
        };

    let redis_url = std::env::var("REDIS_URL").unwrap_or_else(|_| "redis://redis:6379".into());
    let live_room: Arc<dyn backend::services::live_room::LiveRoomBroker> = Arc::new(
        backend::services::live_room_redis::RedisLiveRoomBroker::connect(&redis_url)
            .await
            .map_err(|e| anyhow::anyhow!("live_room broker connect: {e}"))?,
    );

    let recorder: Arc<dyn backend::services::recording::RecorderTool> =
        Arc::new(backend::services::recording::RealFfmpegRecorder::new());
    let recordings_dir = std::env::var("RECORDINGS_DIR").unwrap_or_else(|_| "/recordings".into());
    let local_login = LocalLoginConfig::from_env();
    if local_login.is_enabled() {
        tracing::warn!(
            email = %local_login.email,
            "local login bypass enabled; do not enable this in production"
        );
    }

    // Auto-end overdue live sessions every 60s.
    let pool_for_sweep = pool.clone();
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(60));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            interval.tick().await;
            match backend::db::live_sessions::sweep_auto_end(&pool_for_sweep).await {
                Ok(ended) if !ended.is_empty() => {
                    tracing::info!(count = ended.len(), "auto-ended overdue sessions");
                    // Reconcile attendance for each auto-ended session: close any
                    // rows still open (dropped sockets) so their final segment is
                    // counted. `sweep_auto_end` sets actual_ended_at = now(), so we
                    // finalize up to now() (passing None). Best-effort per session.
                    for (session_id, _tenant_id) in ended {
                        if let Err(e) = backend::db::attendance::finalize_open_for_session(
                            &pool_for_sweep,
                            session_id,
                            None,
                        )
                        .await
                        {
                            tracing::warn!(?e, %session_id, "attendance finalize on sweep failed");
                        }
                    }
                }
                Ok(_) => {}
                Err(e) => tracing::warn!(?e, "sweep_auto_end failed"),
            }
        }
    });

    // Live-room presence eviction every 30s. Production RedisLiveRoomBroker
    // evicts lazily on each presence_count call; this task is a no-op
    // placeholder for future explicit sweep needs.
    let live_room_for_sweep = live_room.clone();
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(30));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            interval.tick().await;
            tracing::trace!("live_room presence sweep tick");
            let _ = live_room_for_sweep.as_ref();
        }
    });

    // Daily live-room chat prune (default 90 days).
    let pool_for_prune = pool.clone();
    let retention_days: i64 = std::env::var("LIVE_ROOM_CHAT_RETENTION_DAYS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(90);
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(24 * 3600));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            interval.tick().await;
            match backend::db::live_room::prune_older_than(&pool_for_prune, retention_days).await {
                Ok(n) if n > 0 => {
                    tracing::info!(rows = n, days = retention_days, "live_room chat prune")
                }
                Ok(_) => {}
                Err(e) => tracing::warn!(?e, "live_room chat prune failed"),
            }
        }
    });

    // Recording sweep: every 60s, find ended sessions needing recording and
    // process a small batch sequentially per tick. The batch (vs the old limit
    // of 1) drains a burst of simultaneously-ended classes far faster — N
    // sessions clear in ~N/batch minutes instead of ~N minutes — while staying
    // sequential so we never run several ffmpeg remuxes concurrently and starve
    // the box. (For higher throughput, switch to a bounded JoinSet here.)
    // Also reset rows that have been stuck in `remuxing`/`uploading` past the
    // grace period — process_one_session never reaches its terminal state
    // when killed mid-pipeline (OOM/restart), and without this they'd sit
    // forever.
    const RECORDING_SWEEP_BATCH: i64 = 3;
    let pool_for_recording = pool.clone();
    let storage_for_recording = storage.clone();
    let bucket_for_recording = bucket_name.clone();
    let recorder_for_recording = recorder.clone();
    let recordings_dir_for_recording = recordings_dir.clone();
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(60));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            interval.tick().await;

            // Reclaim orphaned in-flight rows (stuck > 15 min). These get
            // marked `failed` so the operator/UI can see them — manually
            // retried via POST /v1/sessions/:id/recording/retry.
            let stuck_after = chrono::Duration::minutes(15);
            match backend::db::recordings::list_orphaned_in_progress(
                &pool_for_recording,
                stuck_after,
                10,
            )
            .await
            {
                Ok(orphans) if !orphans.is_empty() => {
                    tracing::warn!(
                        count = orphans.len(),
                        "reclaiming stuck recordings"
                    );
                    for row in orphans {
                        backend::services::recording::mark_orphan_failed(
                            &pool_for_recording,
                            row.id,
                            row.tenant_id,
                            &format!(
                                "stuck in {} for > {} min; reclaimed by sweep",
                                row.processing_status,
                                stuck_after.num_minutes()
                            ),
                        )
                        .await;
                    }
                }
                Ok(_) => {}
                Err(e) => tracing::warn!(?e, "list_orphaned_in_progress failed"),
            }

            match backend::db::recordings::list_ended_sessions_needing_recording(
                &pool_for_recording,
                RECORDING_SWEEP_BATCH,
            )
            .await
            {
                Ok(rows) => {
                    for (session_id, tenant_id, started, ended) in rows {
                        let recordings_dir_buf =
                            std::path::PathBuf::from(&recordings_dir_for_recording);
                        match backend::services::recording::process_one_session(
                            &pool_for_recording,
                            storage_for_recording.as_ref(),
                            &bucket_for_recording,
                            recorder_for_recording.as_ref(),
                            &recordings_dir_buf,
                            tenant_id,
                            session_id,
                            started,
                            ended,
                        )
                        .await
                        {
                            Ok(Some(rec_id)) => {
                                tracing::info!(?rec_id, ?session_id, "recording processed")
                            }
                            Ok(None) => {}
                            Err(e) => {
                                tracing::warn!(?e, ?session_id, "recording processing failed")
                            }
                        }
                    }
                }
                Err(e) => tracing::warn!(?e, "list_ended_sessions_needing_recording failed"),
            }
        }
    });

    // Recording retention janitor — every 24h.
    let pool_for_retention = pool.clone();
    let storage_for_retention = storage.clone();
    let retention_days: i64 = std::env::var("LIVE_ROOM_RECORDING_RETENTION_DAYS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(365);
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(24 * 3600));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            interval.tick().await;
            match backend::services::recording::run_retention_janitor(
                &pool_for_retention,
                storage_for_retention.as_ref(),
                retention_days,
                100,
            )
            .await
            {
                Ok(n) if n > 0 => {
                    tracing::info!(rows = n, days = retention_days, "recording retention prune")
                }
                Ok(_) => {}
                Err(e) => tracing::warn!(?e, "recording retention janitor failed"),
            }
        }
    });

    // Calendar reminders: every ~15 min, notify enrolled students about
    // sessions / assignments due in the next ~24h (deduped via reminders_sent).
    {
        let pool_for_reminders = pool.clone();
        let email_for_reminders = email_notifier.clone();
        let push_for_reminders = push_sender.clone();
        let origin_for_reminders = app_origin.clone();
        tokio::spawn(async move {
            backend::handlers::calendar::run_reminder_loop(
                pool_for_reminders,
                email_for_reminders,
                push_for_reminders,
                origin_for_reminders,
                std::time::Duration::from_secs(15 * 60),
            )
            .await;
        });
    }

    // Outbound webhook delivery worker: every 15s, claim due deliveries
    // (cross-tenant via system context), sign + POST them, record attempts with
    // capped exponential backoff (1m/5m/15m/1h/6h, 6 attempts).
    {
        let pool_for_webhooks = pool.clone();
        tokio::spawn(async move {
            backend::services::webhook_delivery::run_delivery_worker(
                pool_for_webhooks,
                std::time::Duration::from_secs(15),
            )
            .await;
        });
    }

    // Opt-in API rate limiter. Constructed only when AULALITE_RATE_LIMIT=on;
    // otherwise None and no middleware is installed (dev/tests unaffected). If
    // the operator opted in but Redis can't be reached, refuse to run
    // unprotected rather than silently disable it.
    let rate_limit = match backend::services::rate_limit::RateLimitConfig::from_env() {
        Some(cfg) => match backend::services::rate_limit::RateLimitState::connect(&redis_url, cfg)
            .await
        {
            Ok(rl) => {
                tracing::info!("API rate limiting ENABLED (AULALITE_RATE_LIMIT=on)");
                Some(rl)
            }
            Err(e) => return Err(anyhow::anyhow!("rate limiter connect failed: {e}")),
        },
        None => None,
    };

    let app = backend::router(AppState {
        pool,
        verifier,
        email_link_sender,
        app_origin,
        storage,
        bucket_name,
        mediamtx,
        jwt_signer,
        mediamtx_public_webrtc_url,
        mediamtx_public_hls_url,
        live_room,
        recorder,
        recordings_dir,
        local_login,
        mediamtx_auth_shared_secret,
        stripe,
        stripe_webhook_secret,
        email_notifier,
        push_sender,
        rate_limit,
        lti_state: std::sync::Arc::new(backend::services::lti::LtiStateStore::default()),
    });
    let addr: SocketAddr = std::env::var("BIND_ADDR")
        .unwrap_or_else(|_| "0.0.0.0:8080".to_string())
        .parse()?;

    let listener = tokio::net::TcpListener::bind(addr).await?;
    tracing::info!(%addr, "backend listening");
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await?;
    Ok(())
}

/// Resolves when the process receives SIGTERM (container stop / Dokploy redeploy)
/// or Ctrl-C, so axum stops accepting connections and drains in-flight HTTP
/// before exit instead of relying on the 10s SIGKILL fallback. Detached WS tasks
/// and the recording sweep are not tracked by axum's drain — they are torn down
/// on runtime drop — which is acceptable (clients reconnect; the orphan sweep
/// reclaims interrupted remuxes).
async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut sig) => {
                sig.recv().await;
            }
            Err(e) => {
                tracing::warn!(?e, "failed to install SIGTERM handler");
                std::future::pending::<()>().await;
            }
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {}
        _ = terminate => {}
    }
    tracing::info!("shutdown signal received; draining in-flight requests");
}
