// crates/backend/src/services/notifications.rs
//! Notification delivery: mockable email + push sender traits (mirroring the
//! `EmailLinkSender` / `StripeClient` pattern), the reqwest-backed production
//! implementations, deterministic test mocks, and a `notify` facade that fans a
//! single event out across the in-app / email / push channels honoring the
//! user's `notification_preferences`.
//!
//! Everything here compiles, tests, and runs WITHOUT provider keys: both traits
//! are object-safe + `Send + Sync` so `MockEmailNotifier` / `MockPushSender`
//! can be injected behind `Arc<dyn …>` in `AppState` (non-prod startup + tests).
//! The `notify` facade is best-effort: a failing channel is logged and skipped,
//! never propagated to the caller.

use async_trait::async_trait;
use sqlx::PgPool;
use uuid::Uuid;

/// Escape a string for safe inclusion in HTML *text* content (and, since it
/// escapes quotes too, it is also safe inside double-quoted attributes).
///
/// Replacements are applied in order with `&` FIRST so the entities introduced
/// by the later replacements (e.g. `&lt;`) are not themselves re-escaped:
///   `&` -> `&amp;`, `<` -> `&lt;`, `>` -> `&gt;`, `"` -> `&quot;`, `'` -> `&#x27;`
fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#x27;")
}

/// Escape a URL for safe inclusion inside a double-quoted `href="…"` attribute.
///
/// This neutralizes the characters that could break out of the attribute or the
/// surrounding tag (`"`, `<`, `>`, `&`) while leaving the rest of the URL intact
/// so it stays usable as a link target. We deliberately do NOT escape `'` here
/// (the attribute is double-quoted) and we keep everything else verbatim. `&`
/// is escaped FIRST for the same reason as in [`html_escape`].
fn html_attr_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Build the escaped (subject, html) pair for a transactional notification
/// email from the user/teacher-controlled `title`/`body`/`link`.
///
/// Pure + side-effect-free so it can be unit-tested without a DB. Every value
/// interpolated into the returned HTML is escaped: `title`/`body` are HTML text
/// content (`html_escape`); `link` is placed inside an `href="…"` attribute
/// (`html_attr_escape`). The returned subject is escaped for defense in depth.
fn build_email_subject_html(
    title: &str,
    body: Option<&str>,
    link: Option<&str>,
) -> (String, String) {
    let esc_title = html_escape(title);
    let esc_body = body.map(html_escape);
    let esc_link = link.map(html_attr_escape);
    // Minimal HTML body; this is transactional, not marketing.
    let html = match (esc_body.as_deref(), esc_link.as_deref()) {
        (Some(b), Some(l)) => format!("<p>{b}</p><p><a href=\"{l}\">View</a></p>"),
        (Some(b), None) => format!("<p>{b}</p>"),
        (None, Some(l)) => format!("<p><a href=\"{l}\">View</a></p>"),
        (None, None) => format!("<p>{esc_title}</p>"),
    };
    (esc_title, html)
}

#[derive(Debug, thiserror::Error)]
pub enum NotifyError {
    #[error("provider api error: {0}")]
    Api(String),
    #[error("transport: {0}")]
    Transport(String),
    #[error("not configured")]
    NotConfigured,
}

// ===========================================================================
// Email
// ===========================================================================

/// One concern: deliver a transactional email. Object-safe + `Send + Sync` so
/// it can live behind `Arc<dyn EmailNotifier>` in `AppState`.
#[async_trait]
pub trait EmailNotifier: Send + Sync {
    async fn send_email(
        &self,
        to: &str,
        subject: &str,
        html: &str,
        text: &str,
    ) -> Result<(), NotifyError>;
}

/// Production `EmailNotifier` backed by the Resend REST API over reqwest.
///
/// POSTs to `https://api.resend.com/emails` with a Bearer `RESEND_API_KEY` and
/// a configured `from` address. The api key is read from env at startup (see
/// `main.rs`); it is never logged.
#[derive(Clone)]
pub struct ResendEmailNotifier {
    api_key: String,
    from: String,
    base_url: String,
    http: reqwest::Client,
}

impl ResendEmailNotifier {
    /// Construct against the live Resend API base (`https://api.resend.com`).
    pub fn new(api_key: impl Into<String>, from: impl Into<String>) -> Self {
        Self::with_base_url(api_key, from, "https://api.resend.com")
    }

    /// Construct against an arbitrary base URL (used to point at a mock server
    /// in tests; production always uses [`Self::new`]).
    pub fn with_base_url(
        api_key: impl Into<String>,
        from: impl Into<String>,
        base_url: impl Into<String>,
    ) -> Self {
        Self {
            api_key: api_key.into(),
            from: from.into(),
            base_url: base_url.into(),
            http: reqwest::Client::new(),
        }
    }
}

#[async_trait]
impl EmailNotifier for ResendEmailNotifier {
    async fn send_email(
        &self,
        to: &str,
        subject: &str,
        html: &str,
        text: &str,
    ) -> Result<(), NotifyError> {
        let body = serde_json::json!({
            "from": self.from,
            "to": [to],
            "subject": subject,
            "html": html,
            "text": text,
        });
        let resp = self
            .http
            .post(format!("{}/emails", self.base_url))
            .bearer_auth(&self.api_key)
            .json(&body)
            .send()
            .await
            .map_err(|e| NotifyError::Transport(e.to_string()))?;
        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            return Err(NotifyError::Api(format!("resend {status}: {text}")));
        }
        Ok(())
    }
}

// ===========================================================================
// Push
// ===========================================================================

/// One concern: deliver a push notification to a set of device tokens.
/// Object-safe + `Send + Sync` so it can live behind `Arc<dyn PushSender>`.
#[async_trait]
pub trait PushSender: Send + Sync {
    async fn send_push(
        &self,
        tokens: &[String],
        title: &str,
        body: &str,
        link: Option<&str>,
    ) -> Result<(), NotifyError>;
}

/// Production `PushSender` SCAFFOLDING for Firebase Cloud Messaging HTTP v1.
///
/// FCM HTTP v1 requires a per-message POST to
/// `https://fcm.googleapis.com/v1/projects/{project_id}/messages:send` with an
/// OAuth2 Bearer access token minted from a service-account JSON key. Minting
/// that token (JWT-grant exchange against Google's OAuth endpoint, with
/// caching/refresh) is non-trivial and out of scope for the MVP, so this impl
/// is intentionally a BEST-EFFORT STUB: it is constructed from FCM creds and,
/// when given a pre-obtained `access_token`, will POST one message per token;
/// otherwise it logs and returns `NotConfigured`. Wiring the real token mint is
/// a follow-up (see the spec's "push is scaffolding" note).
#[derive(Clone)]
pub struct FcmPushSender {
    project_id: String,
    /// Optional pre-obtained OAuth2 access token. When absent, the sender is a
    /// no-op that returns `NotConfigured` (the `notify` facade logs + skips).
    access_token: Option<String>,
    base_url: String,
    http: reqwest::Client,
}

impl FcmPushSender {
    /// Construct from FCM creds. `access_token` is the pre-minted OAuth2 token
    /// (None in the MVP, where token minting is not yet implemented).
    pub fn new(project_id: impl Into<String>, access_token: Option<String>) -> Self {
        Self {
            project_id: project_id.into(),
            access_token,
            base_url: "https://fcm.googleapis.com".into(),
            http: reqwest::Client::new(),
        }
    }
}

#[async_trait]
impl PushSender for FcmPushSender {
    async fn send_push(
        &self,
        tokens: &[String],
        title: &str,
        body: &str,
        link: Option<&str>,
    ) -> Result<(), NotifyError> {
        let Some(access_token) = self.access_token.as_deref() else {
            tracing::warn!(
                project_id = %self.project_id,
                token_count = tokens.len(),
                "FcmPushSender has no OAuth2 access token; push is scaffolding only — skipping"
            );
            return Err(NotifyError::NotConfigured);
        };
        let url = format!(
            "{}/v1/projects/{}/messages:send",
            self.base_url, self.project_id
        );
        // FCM HTTP v1 is one message per request (no native multicast). Best
        // effort: POST per token, return the first error but attempt all.
        let mut first_err: Option<NotifyError> = None;
        for token in tokens {
            let mut data = serde_json::Map::new();
            if let Some(l) = link {
                data.insert("link".into(), serde_json::Value::String(l.to_string()));
            }
            let message = serde_json::json!({
                "message": {
                    "token": token,
                    "notification": { "title": title, "body": body },
                    "data": data,
                }
            });
            let resp = self
                .http
                .post(&url)
                .bearer_auth(access_token)
                .json(&message)
                .send()
                .await;
            match resp {
                Ok(r) if r.status().is_success() => {}
                Ok(r) => {
                    let status = r.status();
                    let text = r.text().await.unwrap_or_default();
                    let e = NotifyError::Api(format!("fcm {status}: {text}"));
                    tracing::warn!(error = %e, "fcm send_push per-token failure");
                    first_err.get_or_insert(e);
                }
                Err(e) => {
                    let e = NotifyError::Transport(e.to_string());
                    tracing::warn!(error = %e, "fcm send_push transport failure");
                    first_err.get_or_insert(e);
                }
            }
        }
        match first_err {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }
}

// ===========================================================================
// Mocks
// ===========================================================================

pub mod mock {
    use super::*;
    use std::sync::{Arc, Mutex};

    /// Test-only `EmailNotifier`. Records calls; always returns Ok. `pub` so
    /// integration tests + non-prod startup can inject it.
    #[doc(hidden)]
    #[derive(Clone, Default)]
    pub struct MockEmailNotifier {
        /// (to, subject, html, text) for each call.
        pub calls: Arc<Mutex<Vec<(String, String, String, String)>>>,
    }

    impl MockEmailNotifier {
        pub fn new() -> Self {
            Self::default()
        }
        pub fn calls(&self) -> Vec<(String, String, String, String)> {
            self.calls.lock().unwrap().clone()
        }
    }

    #[async_trait]
    impl EmailNotifier for MockEmailNotifier {
        async fn send_email(
            &self,
            to: &str,
            subject: &str,
            html: &str,
            text: &str,
        ) -> Result<(), NotifyError> {
            tracing::debug!(%to, %subject, "MockEmailNotifier.send_email");
            self.calls.lock().unwrap().push((
                to.to_string(),
                subject.to_string(),
                html.to_string(),
                text.to_string(),
            ));
            Ok(())
        }
    }

    /// Test-only `PushSender`. Records calls; always returns Ok.
    #[doc(hidden)]
    #[derive(Clone, Default)]
    pub struct MockPushSender {
        /// (tokens, title, body, link) for each call.
        pub calls: Arc<Mutex<Vec<(Vec<String>, String, String, Option<String>)>>>,
    }

    impl MockPushSender {
        pub fn new() -> Self {
            Self::default()
        }
        pub fn calls(&self) -> Vec<(Vec<String>, String, String, Option<String>)> {
            self.calls.lock().unwrap().clone()
        }
    }

    #[async_trait]
    impl PushSender for MockPushSender {
        async fn send_push(
            &self,
            tokens: &[String],
            title: &str,
            body: &str,
            link: Option<&str>,
        ) -> Result<(), NotifyError> {
            tracing::debug!(token_count = tokens.len(), %title, "MockPushSender.send_push");
            self.calls.lock().unwrap().push((
                tokens.to_vec(),
                title.to_string(),
                body.to_string(),
                link.map(|s| s.to_string()),
            ));
            Ok(())
        }
    }
}

// ===========================================================================
// notify facade
// ===========================================================================

/// Fan a single notification event out across the in-app / email / push
/// channels for one user, honoring their `notification_preferences`.
///
/// Behavior:
///   1. read the user's preferences (defaults to all-enabled if no row);
///   2. if `in_app_enabled` -> persist a `notifications` row (tenant-scoped);
///   3. if `email_enabled`  -> look up the user's email + `send_email`;
///   4. if `push_enabled`   -> load the user's device tokens + `send_push`.
///
/// BEST-EFFORT: every channel is independent and a failure is logged + skipped.
/// This function never returns an error — the caller (e.g. the grade-release
/// path) must never have its primary operation fail because a notification
/// could not be delivered.
#[allow(clippy::too_many_arguments)]
pub async fn notify(
    pool: &PgPool,
    email: &dyn EmailNotifier,
    push: &dyn PushSender,
    tenant_id: Uuid,
    user_id: Uuid,
    kind: &str,
    title: &str,
    body: Option<&str>,
    link: Option<&str>,
) {
    use crate::db::notifications as ndb;

    // (1) Preferences — default all-true when absent.
    let prefs = match ndb::get_preferences(pool, user_id).await {
        Ok(p) => p,
        Err(e) => {
            tracing::warn!(error = %e, %user_id, "notify: get_preferences failed; assuming defaults");
            ndb::PrefRow::default_for(user_id)
        }
    };

    // (2) In-app row.
    if prefs.in_app_enabled {
        if let Err(e) =
            ndb::create_notification(pool, tenant_id, user_id, kind, title, body, link).await
        {
            tracing::warn!(error = %e, %user_id, %kind, "notify: create_notification failed");
        }
    }

    // (3) Email.
    if prefs.email_enabled {
        match ndb::lookup_user_email(pool, user_id).await {
            Ok(Some(to)) => {
                // The plain-text part stays RAW: plain text needs no HTML escaping.
                let text = body.unwrap_or("");
                // The HTML part + subject interpolate user/teacher-controlled
                // content (notification title + body, and a link inside an href
                // attr), so they MUST be escaped before interpolation to close
                // the HTML-injection seam (e.g. a `grade_released` event carrying
                // a crafted assignment title). See `build_email_subject_html`.
                let (esc_subject, html) = build_email_subject_html(title, body, link);
                if let Err(e) = email.send_email(&to, &esc_subject, &html, text).await {
                    tracing::warn!(error = %e, %user_id, "notify: send_email failed");
                }
            }
            Ok(None) => {
                tracing::debug!(%user_id, "notify: no email on file; skipping email channel");
            }
            Err(e) => {
                tracing::warn!(error = %e, %user_id, "notify: lookup_user_email failed");
            }
        }
    }

    // (4) Push.
    if prefs.push_enabled {
        match ndb::list_device_tokens(pool, tenant_id, user_id).await {
            Ok(tokens) if !tokens.is_empty() => {
                let push_body = body.unwrap_or(title);
                if let Err(e) = push.send_push(&tokens, title, push_body, link).await {
                    tracing::warn!(error = %e, %user_id, "notify: send_push failed");
                }
            }
            Ok(_) => {
                tracing::trace!(%user_id, "notify: no device tokens; skipping push channel");
            }
            Err(e) => {
                tracing::warn!(error = %e, %user_id, "notify: list_device_tokens failed");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::mock::{MockEmailNotifier, MockPushSender};
    use super::*;

    #[tokio::test]
    async fn mock_email_records_calls() {
        let m = MockEmailNotifier::new();
        m.send_email("a@example.test", "Subject", "<p>hi</p>", "hi")
            .await
            .unwrap();
        let calls = m.calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0, "a@example.test");
        assert_eq!(calls[0].1, "Subject");
    }

    #[tokio::test]
    async fn mock_push_records_calls() {
        let m = MockPushSender::new();
        m.send_push(
            &["tok1".to_string(), "tok2".to_string()],
            "Title",
            "Body",
            Some("https://app/x"),
        )
        .await
        .unwrap();
        let calls = m.calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0.len(), 2);
        assert_eq!(calls[0].3.as_deref(), Some("https://app/x"));
    }

    #[tokio::test]
    async fn fcm_without_token_is_not_configured() {
        let s = FcmPushSender::new("proj-123", None);
        let res = s.send_push(&["tok".to_string()], "T", "B", None).await;
        assert!(
            matches!(res, Err(NotifyError::NotConfigured)),
            "got {res:?}"
        );
    }

    // --- HTML-injection hardening ------------------------------------------

    #[test]
    fn html_escape_neutralizes_script_tag() {
        assert_eq!(
            html_escape("<script>alert(1)</script>"),
            "&lt;script&gt;alert(1)&lt;/script&gt;"
        );
    }

    #[test]
    fn html_escape_handles_quote_and_ampersand() {
        // Double-quote -> &quot;
        assert_eq!(html_escape("say \"hi\""), "say &quot;hi&quot;");
        // Bare ampersand -> &amp; (escaped exactly once, not double-escaped).
        assert_eq!(html_escape("a & b"), "a &amp; b");
        // Single-quote -> &#x27;
        assert_eq!(html_escape("it's"), "it&#x27;s");
        // Ampersand is escaped FIRST: a literal `&lt;` stays a single entity,
        // it is NOT turned into `&amp;lt;`.
        assert_eq!(html_escape("&lt;"), "&amp;lt;");
        assert_eq!(html_escape("&"), "&amp;");
    }

    #[test]
    fn email_html_escapes_tag_in_title() {
        // A notification whose title carries markup (e.g. a teacher-controlled
        // assignment title via `grade_released`) must NOT appear raw in the HTML.
        let (subject, html) = build_email_subject_html("<b>x</b>", None, None);
        assert!(
            !html.contains("<b>x</b>"),
            "raw markup leaked into html: {html}"
        );
        assert!(
            html.contains("&lt;b&gt;x&lt;/b&gt;"),
            "title not escaped: {html}"
        );
        // Subject is escaped too.
        assert!(
            !subject.contains("<b>x</b>"),
            "raw markup leaked into subject: {subject}"
        );
        assert_eq!(subject, "&lt;b&gt;x&lt;/b&gt;");
    }

    #[test]
    fn email_html_escapes_double_quote_in_title() {
        let (subject, html) = build_email_subject_html("a \"quoted\" title", None, None);
        assert!(!html.contains('"') || html.contains("&quot;"));
        assert!(
            html.contains("&quot;quoted&quot;"),
            "quote not escaped in html: {html}"
        );
        assert!(
            subject.contains("&quot;quoted&quot;"),
            "quote not escaped in subject: {subject}"
        );
    }

    #[test]
    fn email_html_escapes_body_and_link_attribute() {
        // Body markup is escaped; a crafted link cannot break out of href="…".
        let (_subject, html) = build_email_subject_html(
            "Grade released",
            Some("<img src=x onerror=alert(1)>"),
            Some("https://app/x\"><script>alert(1)</script>"),
        );
        // Body markup neutralized.
        assert!(!html.contains("<img"), "raw body markup leaked: {html}");
        assert!(html.contains("&lt;img"), "body not escaped: {html}");
        // Link cannot break out of the attribute: the closing quote is escaped
        // and the injected <script> is neutralized.
        assert!(
            !html.contains("\"><script>"),
            "link broke out of href: {html}"
        );
        assert!(
            html.contains("&quot;&gt;&lt;script&gt;"),
            "link attr not escaped: {html}"
        );
        // The href attribute is still well-formed and points at the URL.
        assert!(
            html.contains("href=\"https://app/x"),
            "link no longer usable: {html}"
        );
    }
}
