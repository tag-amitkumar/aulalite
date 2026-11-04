// crates/backend/src/services/google_drive.rs
//! Google Drive as the home of finished class recordings.
//!
//! When configured, the recording pipeline uploads every remuxed class MP4 into
//! one Drive folder and keeps only the Drive file id. The file is never shared:
//! viewers watch it through AulaLite (`GET /v1/recordings/{id}/stream`), which
//! checks who they are and proxies byte ranges from Drive, so no browser ever
//! receives a Drive URL. Without this configuration recordings keep going to
//! the S3-compatible object store exactly as before.
//!
//! Two ways to authenticate, both env-configured (see `GoogleDriveConfig`):
//! * an OAuth client plus a refresh token issued by the Google account that
//!   owns the Drive. This is the one that works for a personal Drive.
//! * a service account. It has no Drive storage of its own, so its folder must
//!   be in a shared drive it is a member of.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use jsonwebtoken::{Algorithm, EncodingKey, Header};
use serde::{Deserialize, Serialize};

/// `file_assets.bucket` value prefix for an object that lives in Google Drive.
/// The rest of the value is the folder it was uploaded to, and `object_key` is
/// the Drive file id. S3 bucket names cannot contain `:`, so this never collides
/// with an object-store bucket.
pub const DRIVE_BUCKET_PREFIX: &str = "google-drive:";

/// Whether a `file_assets.bucket` value names Google Drive rather than the
/// S3-compatible object store.
pub fn is_drive_bucket(bucket: &str) -> bool {
    bucket.starts_with(DRIVE_BUCKET_PREFIX)
}

const DEFAULT_TOKEN_URI: &str = "https://oauth2.googleapis.com/token";
const DEFAULT_API_BASE_URL: &str = "https://www.googleapis.com";
const DEFAULT_FOLDER_NAME: &str = "AulaLite Recordings";
const DRIVE_SCOPE: &str = "https://www.googleapis.com/auth/drive";
const FOLDER_MIME_TYPE: &str = "application/vnd.google-apps.folder";
const JWT_BEARER_GRANT: &str = "urn:ietf:params:oauth:grant-type:jwt-bearer";
/// Refresh an access token this long before Google says it expires.
const TOKEN_REFRESH_SKEW_SECONDS: i64 = 300;

/// Bytes sent per upload request. Drive requires every chunk but the last to
/// be a multiple of 256 KiB; 8 MiB bounds the memory one upload holds no matter
/// how long the class was, while a 1 GB recording still takes only 128 requests.
pub const UPLOAD_CHUNK_BYTES: usize = 32 * 256 * 1024;
/// Consecutive failed attempts on one chunk before the upload is abandoned.
/// Every attempt resumes from the bytes Drive already has, so a long class is
/// never re-sent from the start because of a transient error.
const MAX_CHUNK_ATTEMPTS: u32 = 8;
/// Ceiling for one chunk PUT: 8 MiB over a slow uplink is well under this.
const CHUNK_TIMEOUT: Duration = Duration::from_secs(300);
/// Ceiling for small metadata/token requests.
const METADATA_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Clone)]
pub enum DriveCredentials {
    /// OAuth client + refresh token of the account whose Drive gets the files.
    RefreshToken {
        client_id: String,
        client_secret: String,
        refresh_token: String,
    },
    /// Service account key (writes into a shared-drive folder).
    ServiceAccount {
        client_email: String,
        private_key: String,
        private_key_id: Option<String>,
    },
}

impl std::fmt::Debug for DriveCredentials {
    // Never print a secret, even in a debug log.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DriveCredentials::RefreshToken { client_id, .. } => f
                .debug_struct("RefreshToken")
                .field("client_id", client_id)
                .finish_non_exhaustive(),
            DriveCredentials::ServiceAccount { client_email, .. } => f
                .debug_struct("ServiceAccount")
                .field("client_email", client_email)
                .finish_non_exhaustive(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct GoogleDriveConfig {
    pub credentials: DriveCredentials,
    /// Folder that receives the recordings. `None`: a folder this app creates
    /// (and then reuses) in the account's My Drive, named `folder_name`. That
    /// works with the narrow `drive.file` scope, which only reaches files the
    /// app itself created.
    pub folder_id: Option<String>,
    pub folder_name: String,
    pub token_uri: String,
    /// `https://www.googleapis.com` in production; overridable for tests.
    pub api_base_url: String,
}

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct DriveConfigError(String);

#[derive(Deserialize)]
struct ServiceAccountKey {
    client_email: Option<String>,
    private_key: Option<String>,
    private_key_id: Option<String>,
}

impl GoogleDriveConfig {
    /// Read the configuration from the process environment. `Ok(None)` means
    /// Drive is not configured and recordings stay in the object store.
    pub fn from_env() -> Result<Option<Self>, DriveConfigError> {
        Self::from_lookup(|name| std::env::var(name).ok())
    }

    pub fn from_lookup(
        lookup: impl Fn(&str) -> Option<String>,
    ) -> Result<Option<Self>, DriveConfigError> {
        let get = |name: &str| {
            lookup(name)
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty())
        };
        let client_id = get("GOOGLE_DRIVE_CLIENT_ID");
        let client_secret = get("GOOGLE_DRIVE_CLIENT_SECRET");
        let refresh_token = get("GOOGLE_DRIVE_REFRESH_TOKEN");
        let key_inline = get("GOOGLE_DRIVE_SERVICE_ACCOUNT_JSON");
        let key_path = get("GOOGLE_DRIVE_SERVICE_ACCOUNT_JSON_PATH");
        let folder_id = get("GOOGLE_DRIVE_FOLDER_ID");

        let any_oauth = client_id.is_some() || client_secret.is_some() || refresh_token.is_some();
        let any_service_account = key_inline.is_some() || key_path.is_some();
        let credentials = match (any_oauth, any_service_account) {
            (false, false) => {
                if folder_id.is_some() {
                    return Err(DriveConfigError(
                        "GOOGLE_DRIVE_FOLDER_ID is set but no Google Drive credentials are: set \
                         GOOGLE_DRIVE_CLIENT_ID, GOOGLE_DRIVE_CLIENT_SECRET and \
                         GOOGLE_DRIVE_REFRESH_TOKEN, or GOOGLE_DRIVE_SERVICE_ACCOUNT_JSON(_PATH)"
                            .into(),
                    ));
                }
                return Ok(None);
            }
            (true, true) => {
                return Err(DriveConfigError(
                    "set either the GOOGLE_DRIVE_CLIENT_ID/_CLIENT_SECRET/_REFRESH_TOKEN OAuth \
                     credentials or GOOGLE_DRIVE_SERVICE_ACCOUNT_JSON(_PATH), not both"
                        .into(),
                ));
            }
            (true, false) => {
                let missing: Vec<&str> = [
                    ("GOOGLE_DRIVE_CLIENT_ID", client_id.is_none()),
                    ("GOOGLE_DRIVE_CLIENT_SECRET", client_secret.is_none()),
                    ("GOOGLE_DRIVE_REFRESH_TOKEN", refresh_token.is_none()),
                ]
                .into_iter()
                .filter_map(|(name, absent)| absent.then_some(name))
                .collect();
                if !missing.is_empty() {
                    return Err(DriveConfigError(format!(
                        "Google Drive OAuth credentials are incomplete: missing {}",
                        missing.join(", ")
                    )));
                }
                DriveCredentials::RefreshToken {
                    client_id: client_id.unwrap_or_default(),
                    client_secret: client_secret.unwrap_or_default(),
                    refresh_token: refresh_token.unwrap_or_default(),
                }
            }
            (false, true) => {
                let raw = match (key_inline, key_path) {
                    (Some(inline), _) => inline,
                    (None, Some(path)) => std::fs::read_to_string(&path).map_err(|e| {
                        DriveConfigError(format!(
                            "GOOGLE_DRIVE_SERVICE_ACCOUNT_JSON_PATH could not be read: {e}"
                        ))
                    })?,
                    (None, None) => unreachable!("any_service_account is true"),
                };
                let key: ServiceAccountKey = serde_json::from_str(&raw).map_err(|e| {
                    DriveConfigError(format!(
                        "the Google Drive service account key is not valid JSON: {e}"
                    ))
                })?;
                let non_empty =
                    |v: Option<String>| v.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
                let client_email = non_empty(key.client_email).ok_or_else(|| {
                    DriveConfigError("the service account key has no client_email".into())
                })?;
                let private_key = non_empty(key.private_key).ok_or_else(|| {
                    DriveConfigError("the service account key has no private_key".into())
                })?;
                if folder_id.is_none() {
                    return Err(DriveConfigError(
                        "a service account has no Drive storage of its own: set \
                         GOOGLE_DRIVE_FOLDER_ID to a folder in a shared drive it can add files to"
                            .into(),
                    ));
                }
                DriveCredentials::ServiceAccount {
                    client_email,
                    private_key,
                    private_key_id: non_empty(key.private_key_id),
                }
            }
        };

        Ok(Some(Self {
            credentials,
            folder_id,
            folder_name: get("GOOGLE_DRIVE_FOLDER_NAME")
                .unwrap_or_else(|| DEFAULT_FOLDER_NAME.to_string()),
            token_uri: get("GOOGLE_DRIVE_TOKEN_URI")
                .unwrap_or_else(|| DEFAULT_TOKEN_URI.to_string()),
            api_base_url: get("GOOGLE_DRIVE_API_BASE_URL")
                .map(|url| url.trim_end_matches('/').to_string())
                .unwrap_or_else(|| DEFAULT_API_BASE_URL.to_string()),
        }))
    }
}

#[derive(Debug, thiserror::Error)]
pub enum DriveError {
    #[error("google drive authentication failed: {0}")]
    Auth(String),
    #[error("google drive unreachable: {0}")]
    Transport(String),
    #[error("google drive returned {status}: {message}")]
    Api { status: u16, message: String },
    #[error("google drive file not found")]
    NotFound,
    #[error("google drive upload: {0}")]
    Upload(String),
    #[error("io: {0}")]
    Io(String),
}

impl DriveError {
    /// Worth retrying: the network, a Google-side hiccup, throttling, or an
    /// access token that expired early (a fresh one is minted on retry).
    fn is_transient(&self) -> bool {
        match self {
            DriveError::Transport(_) => true,
            DriveError::Api { status, .. } => matches!(*status, 401 | 408 | 429) || *status >= 500,
            _ => false,
        }
    }
}

/// Pause before retry `attempt` (1-based): 1s, 2s, 4s … capped at 32s.
fn backoff(attempt: u32) -> Duration {
    Duration::from_millis(500 * 2u64.pow(attempt.clamp(1, 6)))
}

/// What Drive returns about a file we created.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct DriveFile {
    pub id: String,
    /// Drive encodes int64 fields as JSON strings.
    #[serde(default)]
    pub size: Option<String>,
}

/// Metadata a recording upload carries into Drive.
#[derive(Debug, Clone, Default)]
pub struct UploadMetadata {
    pub name: String,
    pub mime_type: String,
    pub description: Option<String>,
    /// Private, app-visible key/values (tenant, session and recording ids), so
    /// an operator can trace any file in the folder back to its class.
    pub app_properties: BTreeMap<String, String>,
}

#[derive(Clone)]
struct CachedToken {
    value: String,
    expires_at_unix: i64,
}

/// Talks to the Google Drive v3 REST API with the configured credentials.
pub struct GoogleDriveClient {
    cfg: GoogleDriveConfig,
    http: reqwest::Client,
    token: Mutex<Option<CachedToken>>,
    /// The resolved destination folder (configured, or found/created once).
    folder: tokio::sync::Mutex<Option<String>>,
}

#[derive(Serialize)]
struct ServiceAccountClaims<'a> {
    iss: &'a str,
    scope: &'a str,
    aud: &'a str,
    iat: i64,
    exp: i64,
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    expires_in: Option<i64>,
}

#[derive(Deserialize)]
struct FileList {
    #[serde(default)]
    files: Vec<DriveFile>,
}

/// Outcome of asking Drive how much of a resumable upload it holds.
enum UploadProgress {
    /// Drive has every byte before this offset.
    Resume(u64),
    /// The upload already completed.
    Done(DriveFile),
}

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

/// The next byte Drive wants, from a `308 Resume Incomplete` response's
/// `Range: bytes=0-<last>` header. No header means Drive has nothing yet.
pub fn next_upload_offset(range_header: Option<&str>) -> Option<u64> {
    let Some(value) = range_header else {
        return Some(0);
    };
    let last = value.trim().strip_prefix("bytes=")?.split('-').nth(1)?;
    last.trim().parse::<u64>().ok().map(|last| last + 1)
}

/// `Content-Range` for the chunk `[start, start + len)` of a `total`-byte file.
pub fn chunk_content_range(start: u64, len: u64, total: u64) -> String {
    format!("bytes {start}-{}/{total}", start + len - 1)
}

/// Escape a literal for a Drive `q` search expression.
fn drive_query_literal(value: &str) -> String {
    value.replace('\\', "\\\\").replace('\'', "\\'")
}

/// A short, secret-free description of a Drive or OAuth error body.
fn describe_error_body(body: &str) -> String {
    #[derive(Deserialize)]
    struct ApiErrorBody {
        error: ApiErrorValue,
        #[serde(default)]
        error_description: Option<String>,
    }
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum ApiErrorValue {
        Detailed {
            #[serde(default)]
            message: Option<String>,
            #[serde(default)]
            errors: Vec<ApiErrorItem>,
        },
        Code(String),
    }
    #[derive(Deserialize)]
    struct ApiErrorItem {
        #[serde(default)]
        reason: Option<String>,
    }
    let text = match serde_json::from_str::<ApiErrorBody>(body) {
        Ok(ApiErrorBody {
            error: ApiErrorValue::Detailed { message, errors },
            ..
        }) => {
            let reason = errors.into_iter().find_map(|e| e.reason);
            match (message, reason) {
                (Some(m), Some(r)) => format!("{m} ({r})"),
                (Some(m), None) => m,
                (None, Some(r)) => r,
                (None, None) => "no detail".to_string(),
            }
        }
        Ok(ApiErrorBody {
            error: ApiErrorValue::Code(code),
            error_description,
        }) => match error_description {
            Some(d) => format!("{code}: {d}"),
            None => code,
        },
        Err(_) => body.to_string(),
    };
    text.replace(['\n', '\r'], " ").chars().take(300).collect()
}

async fn error_from(resp: reqwest::Response) -> DriveError {
    let status = resp.status().as_u16();
    let body = crate::services::bounded_http::text(resp, 16 * 1024)
        .await
        .unwrap_or_default();
    if status == 404 {
        return DriveError::NotFound;
    }
    DriveError::Api {
        status,
        message: describe_error_body(&body),
    }
}

impl GoogleDriveClient {
    pub fn new(cfg: GoogleDriveConfig) -> Self {
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(10))
            .build()
            .expect("static Google Drive HTTP client configuration must be valid");
        Self {
            cfg,
            http,
            token: Mutex::new(None),
            folder: tokio::sync::Mutex::new(None),
        }
    }

    pub fn config(&self) -> &GoogleDriveConfig {
        &self.cfg
    }

    /// A valid access token, minted on first use and cached until shortly
    /// before it expires.
    async fn access_token(&self) -> Result<String, DriveError> {
        if let Some(token) = self.token.lock().unwrap().clone() {
            if token.expires_at_unix - TOKEN_REFRESH_SKEW_SECONDS > now_unix() {
                return Ok(token.value);
            }
        }
        let token = self.mint_access_token().await?;
        let value = token.value.clone();
        *self.token.lock().unwrap() = Some(token);
        Ok(value)
    }

    /// Forget the cached token (Drive answered 401: revoked or expired early).
    fn invalidate_token(&self) {
        *self.token.lock().unwrap() = None;
    }

    async fn mint_access_token(&self) -> Result<CachedToken, DriveError> {
        let now = now_unix();
        let form: Vec<(&str, String)> = match &self.cfg.credentials {
            DriveCredentials::RefreshToken {
                client_id,
                client_secret,
                refresh_token,
            } => vec![
                ("grant_type", "refresh_token".to_string()),
                ("client_id", client_id.clone()),
                ("client_secret", client_secret.clone()),
                ("refresh_token", refresh_token.clone()),
            ],
            DriveCredentials::ServiceAccount {
                client_email,
                private_key,
                private_key_id,
            } => {
                let mut header = Header::new(Algorithm::RS256);
                header.typ = Some("JWT".into());
                header.kid = private_key_id.clone();
                let claims = ServiceAccountClaims {
                    iss: client_email,
                    scope: DRIVE_SCOPE,
                    aud: &self.cfg.token_uri,
                    iat: now,
                    exp: now + 3600,
                };
                let key = EncodingKey::from_rsa_pem(private_key.as_bytes())
                    .map_err(|e| DriveError::Auth(format!("service account key: {e}")))?;
                let assertion = jsonwebtoken::encode(&header, &claims, &key)
                    .map_err(|e| DriveError::Auth(format!("service account jwt: {e}")))?;
                vec![
                    ("grant_type", JWT_BEARER_GRANT.to_string()),
                    ("assertion", assertion),
                ]
            }
        };
        let resp = self
            .http
            .post(&self.cfg.token_uri)
            .form(&form)
            .timeout(METADATA_TIMEOUT)
            .send()
            .await
            .map_err(|e| DriveError::Transport(e.without_url().to_string()))?;
        let status = resp.status();
        let body = crate::services::bounded_http::text(resp, 64 * 1024)
            .await
            .map_err(|e| DriveError::Transport(e.to_string()))?;
        if !status.is_success() {
            return Err(DriveError::Auth(format!(
                "token endpoint {}: {}",
                status.as_u16(),
                describe_error_body(&body)
            )));
        }
        let parsed: TokenResponse = serde_json::from_str(&body)
            .map_err(|e| DriveError::Auth(format!("token response: {e}")))?;
        Ok(CachedToken {
            value: parsed.access_token,
            expires_at_unix: now + parsed.expires_in.unwrap_or(3600),
        })
    }

    fn files_url(&self) -> String {
        format!("{}/drive/v3/files", self.cfg.api_base_url)
    }

    fn file_url(&self, file_id: &str) -> String {
        let id: String =
            percent_encoding::utf8_percent_encode(file_id, percent_encoding::NON_ALPHANUMERIC)
                .collect();
        format!("{}/drive/v3/files/{id}", self.cfg.api_base_url)
    }

    /// The folder recordings go into: the configured one, or the app's own
    /// folder, found or created once and then remembered.
    pub async fn folder_id(&self) -> Result<String, DriveError> {
        if let Some(id) = &self.cfg.folder_id {
            return Ok(id.clone());
        }
        let mut resolved = self.folder.lock().await;
        if let Some(id) = resolved.as_ref() {
            return Ok(id.clone());
        }
        let id = match self.find_app_folder().await? {
            Some(id) => id,
            None => self.create_app_folder().await?,
        };
        *resolved = Some(id.clone());
        Ok(id)
    }

    async fn find_app_folder(&self) -> Result<Option<String>, DriveError> {
        let q = format!(
            "mimeType = '{FOLDER_MIME_TYPE}' and name = '{}' and 'root' in parents and trashed = false",
            drive_query_literal(&self.cfg.folder_name)
        );
        let token = self.access_token().await?;
        let resp = self
            .http
            .get(self.files_url())
            .bearer_auth(token)
            .query(&[
                ("q", q.as_str()),
                ("spaces", "drive"),
                ("fields", "files(id)"),
                ("pageSize", "1"),
            ])
            .timeout(METADATA_TIMEOUT)
            .send()
            .await
            .map_err(|e| DriveError::Transport(e.without_url().to_string()))?;
        if !resp.status().is_success() {
            return Err(error_from(resp).await);
        }
        let list: FileList = crate::services::bounded_http::json(resp, 64 * 1024)
            .await
            .map_err(|e| DriveError::Upload(format!("folder search response: {e}")))?;
        Ok(list.files.into_iter().next().map(|f| f.id))
    }

    async fn create_app_folder(&self) -> Result<String, DriveError> {
        let token = self.access_token().await?;
        let resp = self
            .http
            .post(self.files_url())
            .bearer_auth(token)
            .query(&[("fields", "id")])
            .json(&serde_json::json!({
                "name": self.cfg.folder_name,
                "mimeType": FOLDER_MIME_TYPE,
                "parents": ["root"],
            }))
            .timeout(METADATA_TIMEOUT)
            .send()
            .await
            .map_err(|e| DriveError::Transport(e.without_url().to_string()))?;
        if !resp.status().is_success() {
            return Err(error_from(resp).await);
        }
        let folder: DriveFile = crate::services::bounded_http::json(resp, 64 * 1024)
            .await
            .map_err(|e| DriveError::Upload(format!("folder create response: {e}")))?;
        tracing::info!(folder_id = %folder.id, "created Google Drive recordings folder");
        Ok(folder.id)
    }

    /// Check the credentials and the destination folder (startup self-test).
    pub async fn verify(&self) -> Result<String, DriveError> {
        let folder = self.folder_id().await?;
        let token = self.access_token().await?;
        let resp = self
            .http
            .get(self.file_url(&folder))
            .bearer_auth(token)
            .query(&[("fields", "id"), ("supportsAllDrives", "true")])
            .timeout(METADATA_TIMEOUT)
            .send()
            .await
            .map_err(|e| DriveError::Transport(e.without_url().to_string()))?;
        if !resp.status().is_success() {
            return Err(error_from(resp).await);
        }
        Ok(folder)
    }

    /// Upload `path` into the recordings folder with a resumable upload,
    /// streaming it from disk one chunk at a time. Returns the new file and the
    /// folder it went into. The file gets no sharing permission: it stays
    /// visible only to the Drive's owner (or the shared drive's members).
    pub async fn upload_file(
        &self,
        path: &Path,
        metadata: &UploadMetadata,
    ) -> Result<(DriveFile, String), DriveError> {
        use tokio::io::{AsyncReadExt, AsyncSeekExt};

        let total = tokio::fs::metadata(path)
            .await
            .map_err(|e| DriveError::Io(format!("stat upload file: {e}")))?
            .len();
        if total == 0 {
            return Err(DriveError::Upload(
                "refusing to upload an empty file".into(),
            ));
        }
        let folder = self.folder_id().await?;
        let session = self
            .start_resumable_upload(&folder, metadata, total)
            .await?;

        let mut file = tokio::fs::File::open(path)
            .await
            .map_err(|e| DriveError::Io(format!("open upload file: {e}")))?;
        let mut buf = vec![0u8; UPLOAD_CHUNK_BYTES];
        let mut offset: u64 = 0;
        let mut failures: u32 = 0;
        loop {
            if offset >= total {
                return Err(DriveError::Upload(format!(
                    "drive reported {offset} bytes received of a {total}-byte file"
                )));
            }
            let len = (total - offset).min(UPLOAD_CHUNK_BYTES as u64) as usize;
            file.seek(std::io::SeekFrom::Start(offset))
                .await
                .map_err(|e| DriveError::Io(format!("seek upload file: {e}")))?;
            file.read_exact(&mut buf[..len])
                .await
                .map_err(|e| DriveError::Io(format!("read upload file: {e}")))?;

            let reason = match self.send_chunk(&session, &buf[..len], offset, total).await {
                Ok(UploadProgress::Resume(next)) => {
                    offset = next;
                    failures = 0;
                    continue;
                }
                Ok(UploadProgress::Done(file)) => {
                    return self
                        .confirm_complete(file, total)
                        .map(|file| (file, folder));
                }
                Err(e) if e.is_transient() => e.to_string(),
                Err(e) => return Err(e),
            };

            // Interrupted. Send nothing more until Drive says how much of the
            // file it holds; a failed status query is retried the same way.
            loop {
                failures += 1;
                if failures >= MAX_CHUNK_ATTEMPTS {
                    return Err(DriveError::Upload(format!(
                        "gave up after {failures} attempts at byte {offset} of {total}: {reason}"
                    )));
                }
                tracing::warn!(attempt = failures, offset, total, %reason, "drive upload interrupted; resuming");
                tokio::time::sleep(backoff(failures)).await;
                match self.query_upload_progress(&session, total).await {
                    Ok(UploadProgress::Resume(have)) => {
                        offset = have;
                        break;
                    }
                    Ok(UploadProgress::Done(file)) => {
                        return self
                            .confirm_complete(file, total)
                            .map(|file| (file, folder));
                    }
                    Err(e) if e.is_transient() => continue,
                    Err(e) => return Err(e),
                }
            }
        }
    }

    async fn send_chunk(
        &self,
        session: &str,
        chunk: &[u8],
        offset: u64,
        total: u64,
    ) -> Result<UploadProgress, DriveError> {
        let token = self.access_token().await?;
        let resp = self
            .http
            .put(session)
            .bearer_auth(token)
            .header(reqwest::header::CONTENT_LENGTH, chunk.len())
            .header(
                reqwest::header::CONTENT_RANGE,
                chunk_content_range(offset, chunk.len() as u64, total),
            )
            .body(chunk.to_vec())
            .timeout(CHUNK_TIMEOUT)
            .send()
            .await
            .map_err(|e| DriveError::Transport(e.without_url().to_string()))?;
        self.read_upload_response(resp).await
    }

    /// Interpret an upload-session answer (to a chunk or a status query):
    /// `308 Resume Incomplete` carries what Drive holds, success carries the
    /// finished file.
    async fn read_upload_response(
        &self,
        resp: reqwest::Response,
    ) -> Result<UploadProgress, DriveError> {
        let status = resp.status();
        if status == reqwest::StatusCode::PERMANENT_REDIRECT {
            let range = resp
                .headers()
                .get(reqwest::header::RANGE)
                .and_then(|v| v.to_str().ok());
            return next_upload_offset(range)
                .map(UploadProgress::Resume)
                .ok_or_else(|| DriveError::Upload("unreadable Range on 308 response".into()));
        }
        if status.is_success() {
            let file: DriveFile = crate::services::bounded_http::json(resp, 64 * 1024)
                .await
                .map_err(|e| DriveError::Upload(format!("upload response: {e}")))?;
            return Ok(UploadProgress::Done(file));
        }
        if status == reqwest::StatusCode::UNAUTHORIZED {
            self.invalidate_token();
        }
        Err(error_from(resp).await)
    }

    fn confirm_complete(&self, file: DriveFile, total: u64) -> Result<DriveFile, DriveError> {
        match file.size.as_deref().map(str::parse::<u64>) {
            Some(Ok(size)) if size != total => Err(DriveError::Upload(format!(
                "drive stored {size} bytes of {total}"
            ))),
            _ => Ok(file),
        }
    }

    async fn start_resumable_upload(
        &self,
        folder: &str,
        metadata: &UploadMetadata,
        total: u64,
    ) -> Result<String, DriveError> {
        let body = serde_json::json!({
            "name": metadata.name,
            "mimeType": metadata.mime_type,
            "parents": [folder],
            "description": metadata.description,
            "appProperties": metadata.app_properties,
            // Readers of the file in Drive itself cannot download, print or
            // copy it; only its owner/editors manage it.
            "copyRequiresWriterPermission": true,
        });
        let mut attempt = 0;
        loop {
            attempt += 1;
            let started = async {
                let token = self.access_token().await?;
                let resp = self
                    .http
                    .post(format!("{}/upload/drive/v3/files", self.cfg.api_base_url))
                    .bearer_auth(token)
                    .query(&[
                        ("uploadType", "resumable"),
                        ("supportsAllDrives", "true"),
                        ("fields", "id,size"),
                    ])
                    .header("X-Upload-Content-Type", metadata.mime_type.as_str())
                    .header("X-Upload-Content-Length", total)
                    .json(&body)
                    .timeout(METADATA_TIMEOUT)
                    .send()
                    .await
                    .map_err(|e| DriveError::Transport(e.without_url().to_string()))?;
                if !resp.status().is_success() {
                    if resp.status() == reqwest::StatusCode::UNAUTHORIZED {
                        self.invalidate_token();
                    }
                    return Err(error_from(resp).await);
                }
                resp.headers()
                    .get(reqwest::header::LOCATION)
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_string)
                    .ok_or_else(|| DriveError::Upload("no upload session URL returned".into()))
            }
            .await;
            match started {
                Err(e) if e.is_transient() && attempt < 4 => {
                    tracing::warn!(attempt, error = %e, "starting the drive upload failed; retrying");
                    tokio::time::sleep(backoff(attempt)).await;
                }
                other => return other,
            }
        }
    }

    async fn query_upload_progress(
        &self,
        session: &str,
        total: u64,
    ) -> Result<UploadProgress, DriveError> {
        let token = self.access_token().await?;
        let resp = self
            .http
            .put(session)
            .bearer_auth(token)
            .header(reqwest::header::CONTENT_LENGTH, 0)
            .header(reqwest::header::CONTENT_RANGE, format!("bytes */{total}"))
            .timeout(METADATA_TIMEOUT)
            .send()
            .await
            .map_err(|e| DriveError::Transport(e.without_url().to_string()))?;
        self.read_upload_response(resp).await
    }

    /// Open the file's bytes, optionally a single `Range`, for proxying to a
    /// viewer. 200/206/416 come back as-is; the caller relays them.
    pub async fn open_media(
        &self,
        file_id: &str,
        range: Option<&str>,
    ) -> Result<reqwest::Response, DriveError> {
        for attempt in 1..=2 {
            let token = self.access_token().await?;
            let mut req = self
                .http
                .get(self.file_url(file_id))
                .bearer_auth(token)
                .query(&[("alt", "media"), ("supportsAllDrives", "true")]);
            if let Some(range) = range {
                req = req.header(reqwest::header::RANGE, range);
            }
            let resp = req
                .send()
                .await
                .map_err(|e| DriveError::Transport(e.without_url().to_string()))?;
            match resp.status().as_u16() {
                200 | 206 | 416 => return Ok(resp),
                401 if attempt == 1 => self.invalidate_token(),
                _ => return Err(error_from(resp).await),
            }
        }
        Err(DriveError::Auth(
            "drive rejected a freshly minted token".into(),
        ))
    }

    /// Remove a recording's file. Already gone counts as done. Where the
    /// credentials may not delete outright (a shared drive "content manager"),
    /// the file is moved to the trash, which Drive empties on its own.
    pub async fn delete_file(&self, file_id: &str) -> Result<(), DriveError> {
        let token = self.access_token().await?;
        let resp = self
            .http
            .delete(self.file_url(file_id))
            .bearer_auth(&token)
            .query(&[("supportsAllDrives", "true")])
            .timeout(METADATA_TIMEOUT)
            .send()
            .await
            .map_err(|e| DriveError::Transport(e.without_url().to_string()))?;
        match resp.status().as_u16() {
            200 | 204 | 404 => Ok(()),
            403 => {
                let trashed = self
                    .http
                    .patch(self.file_url(file_id))
                    .bearer_auth(&token)
                    .query(&[("supportsAllDrives", "true"), ("fields", "id")])
                    .json(&serde_json::json!({ "trashed": true }))
                    .timeout(METADATA_TIMEOUT)
                    .send()
                    .await
                    .map_err(|e| DriveError::Transport(e.without_url().to_string()))?;
                if trashed.status().is_success() || trashed.status().as_u16() == 404 {
                    Ok(())
                } else {
                    Err(error_from(trashed).await)
                }
            }
            _ => Err(error_from(resp).await),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lookup<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |name| {
            pairs
                .iter()
                .find(|(k, _)| *k == name)
                .map(|(_, v)| v.to_string())
        }
    }

    #[test]
    fn drive_is_off_when_nothing_is_configured() {
        assert!(GoogleDriveConfig::from_lookup(lookup(&[]))
            .unwrap()
            .is_none());
        // Blank values count as unset (compose passes unset vars through as "").
        assert!(
            GoogleDriveConfig::from_lookup(lookup(&[("GOOGLE_DRIVE_CLIENT_ID", "  ")]))
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn refresh_token_credentials_need_all_three_values() {
        let cfg = GoogleDriveConfig::from_lookup(lookup(&[
            ("GOOGLE_DRIVE_CLIENT_ID", "id.apps.googleusercontent.com"),
            ("GOOGLE_DRIVE_CLIENT_SECRET", "secret"),
            ("GOOGLE_DRIVE_REFRESH_TOKEN", "1//refresh"),
        ]))
        .unwrap()
        .unwrap();
        assert!(matches!(
            cfg.credentials,
            DriveCredentials::RefreshToken { .. }
        ));
        assert_eq!(cfg.folder_id, None);
        assert_eq!(cfg.folder_name, "AulaLite Recordings");
        assert_eq!(cfg.token_uri, "https://oauth2.googleapis.com/token");
        assert_eq!(cfg.api_base_url, "https://www.googleapis.com");

        let err = GoogleDriveConfig::from_lookup(lookup(&[
            ("GOOGLE_DRIVE_CLIENT_ID", "id"),
            ("GOOGLE_DRIVE_REFRESH_TOKEN", "1//refresh"),
        ]))
        .unwrap_err();
        assert!(
            err.to_string().contains("GOOGLE_DRIVE_CLIENT_SECRET"),
            "{err}"
        );
    }

    #[test]
    fn a_folder_without_credentials_is_a_configuration_error() {
        let err = GoogleDriveConfig::from_lookup(lookup(&[("GOOGLE_DRIVE_FOLDER_ID", "abc")]))
            .unwrap_err();
        assert!(
            err.to_string().contains("no Google Drive credentials"),
            "{err}"
        );
    }

    #[test]
    fn both_credential_kinds_at_once_is_ambiguous() {
        let err = GoogleDriveConfig::from_lookup(lookup(&[
            ("GOOGLE_DRIVE_CLIENT_ID", "id"),
            ("GOOGLE_DRIVE_CLIENT_SECRET", "secret"),
            ("GOOGLE_DRIVE_REFRESH_TOKEN", "1//refresh"),
            ("GOOGLE_DRIVE_SERVICE_ACCOUNT_JSON", "{}"),
        ]))
        .unwrap_err();
        assert!(err.to_string().contains("not both"), "{err}");
    }

    #[test]
    fn a_service_account_needs_a_shared_drive_folder() {
        let key = r#"{"client_email":"rec@proj.iam.gserviceaccount.com","private_key":"-----BEGIN PRIVATE KEY-----\nx\n-----END PRIVATE KEY-----\n","private_key_id":"kid"}"#;
        let err =
            GoogleDriveConfig::from_lookup(lookup(&[("GOOGLE_DRIVE_SERVICE_ACCOUNT_JSON", key)]))
                .unwrap_err();
        assert!(err.to_string().contains("shared drive"), "{err}");

        let cfg = GoogleDriveConfig::from_lookup(lookup(&[
            ("GOOGLE_DRIVE_SERVICE_ACCOUNT_JSON", key),
            ("GOOGLE_DRIVE_FOLDER_ID", "0ABCsharedFolder"),
        ]))
        .unwrap()
        .unwrap();
        match &cfg.credentials {
            DriveCredentials::ServiceAccount {
                client_email,
                private_key_id,
                ..
            } => {
                assert_eq!(client_email, "rec@proj.iam.gserviceaccount.com");
                assert_eq!(private_key_id.as_deref(), Some("kid"));
            }
            other => panic!("expected a service account, got {other:?}"),
        }
        assert_eq!(cfg.folder_id.as_deref(), Some("0ABCsharedFolder"));
    }

    #[test]
    fn debug_output_never_contains_secrets() {
        let cfg = GoogleDriveConfig::from_lookup(lookup(&[
            ("GOOGLE_DRIVE_CLIENT_ID", "visible-client-id"),
            ("GOOGLE_DRIVE_CLIENT_SECRET", "SUPER-SECRET"),
            ("GOOGLE_DRIVE_REFRESH_TOKEN", "REFRESH-SECRET"),
        ]))
        .unwrap()
        .unwrap();
        let printed = format!("{cfg:?}");
        assert!(printed.contains("visible-client-id"));
        assert!(!printed.contains("SUPER-SECRET"));
        assert!(!printed.contains("REFRESH-SECRET"));
    }

    #[test]
    fn upload_offsets_follow_the_range_drive_reports() {
        assert_eq!(next_upload_offset(None), Some(0));
        assert_eq!(next_upload_offset(Some("bytes=0-8388607")), Some(8_388_608));
        assert_eq!(next_upload_offset(Some("garbage")), None);
        assert_eq!(
            chunk_content_range(0, 8_388_608, 20_000_000),
            "bytes 0-8388607/20000000"
        );
        assert_eq!(
            chunk_content_range(16_777_216, 3_222_784, 20_000_000),
            "bytes 16777216-19999999/20000000"
        );
        assert_eq!(UPLOAD_CHUNK_BYTES % (256 * 1024), 0);
    }

    #[test]
    fn drive_buckets_are_told_apart_from_object_store_buckets() {
        assert!(is_drive_bucket("google-drive:1AbC"));
        assert!(!is_drive_bucket("aulalite"));
    }

    /// A small in-process stand-in for the Drive v3 + OAuth endpoints the
    /// client uses, so the real client code runs end to end.
    mod fake_drive {
        use axum::body::Bytes;
        use axum::extract::{Path, Query, State};
        use axum::http::{HeaderMap, StatusCode};
        use axum::response::{IntoResponse, Response};
        use axum::routing::{get, post};
        use axum::{Form, Json, Router};
        use std::collections::HashMap;
        use std::sync::{Arc, Mutex};

        #[derive(Default)]
        pub struct Drive {
            pub base: String,
            pub tokens_minted: u32,
            pub files: HashMap<String, (serde_json::Value, Vec<u8>)>,
            pub folders_created: u32,
            sessions: HashMap<String, (serde_json::Value, u64, Vec<u8>)>,
            pub chunk_puts: u32,
            /// Answer this (1-based) chunk PUT with a 503 and drop its bytes.
            pub fail_chunk_put: Option<u32>,
            pub saw_permissions_call: bool,
        }
        pub type Shared = Arc<Mutex<Drive>>;

        fn authorized(drive: &Drive, headers: &HeaderMap) -> bool {
            headers
                .get("authorization")
                .and_then(|v| v.to_str().ok())
                .is_some_and(|v| v.starts_with("Bearer tok-") && drive.tokens_minted > 0)
        }

        async fn token(
            State(d): State<Shared>,
            Form(form): Form<HashMap<String, String>>,
        ) -> Response {
            let ok = form.get("grant_type").map(String::as_str) == Some("refresh_token")
                && form.get("refresh_token").map(String::as_str) == Some("1//refresh")
                && form.get("client_secret").map(String::as_str) == Some("secret");
            if !ok {
                return (StatusCode::BAD_REQUEST, r#"{"error":"invalid_grant"}"#).into_response();
            }
            let mut d = d.lock().unwrap();
            d.tokens_minted += 1;
            Json(serde_json::json!({ "access_token": format!("tok-{}", d.tokens_minted), "expires_in": 3599 }))
                .into_response()
        }

        /// files.list: searching for the app folder.
        async fn list_files(
            State(d): State<Shared>,
            headers: HeaderMap,
            Query(q): Query<HashMap<String, String>>,
        ) -> Response {
            let d = d.lock().unwrap();
            if !authorized(&d, &headers) {
                return StatusCode::UNAUTHORIZED.into_response();
            }
            let query = q.get("q").cloned().unwrap_or_default();
            let found: Vec<_> = d
                .files
                .iter()
                .filter(|(_, (meta, _))| {
                    meta["mimeType"] == "application/vnd.google-apps.folder"
                        && query.contains(meta["name"].as_str().unwrap_or("?"))
                })
                .map(|(id, _)| serde_json::json!({ "id": id }))
                .collect();
            Json(serde_json::json!({ "files": found })).into_response()
        }

        /// files.create: making the app folder.
        async fn create_file(
            State(d): State<Shared>,
            headers: HeaderMap,
            Json(meta): Json<serde_json::Value>,
        ) -> Response {
            let mut d = d.lock().unwrap();
            if !authorized(&d, &headers) {
                return StatusCode::UNAUTHORIZED.into_response();
            }
            d.folders_created += 1;
            let id = format!("folder-{}", d.folders_created);
            d.files.insert(id.clone(), (meta, Vec::new()));
            Json(serde_json::json!({ "id": id })).into_response()
        }

        async fn start_upload(
            State(d): State<Shared>,
            headers: HeaderMap,
            Query(q): Query<HashMap<String, String>>,
            Json(meta): Json<serde_json::Value>,
        ) -> Response {
            let mut d = d.lock().unwrap();
            if !authorized(&d, &headers)
                || q.get("uploadType").map(String::as_str) != Some("resumable")
            {
                return StatusCode::BAD_REQUEST.into_response();
            }
            let total: u64 = headers["x-upload-content-length"]
                .to_str()
                .unwrap()
                .parse()
                .unwrap();
            let id = format!("u{}", d.sessions.len() + 1);
            d.sessions.insert(id.clone(), (meta, total, Vec::new()));
            let location = format!(
                "{}/upload/drive/v3/files?uploadType=resumable&upload_id={id}",
                d.base
            );
            (StatusCode::OK, [("location", location)]).into_response()
        }

        async fn put_chunk(
            State(d): State<Shared>,
            headers: HeaderMap,
            Query(q): Query<HashMap<String, String>>,
            body: Bytes,
        ) -> Response {
            let mut d = d.lock().unwrap();
            let upload_id = q["upload_id"].clone();
            let range = headers["content-range"].to_str().unwrap().to_string();
            let is_query = range.starts_with("bytes */");
            if !is_query {
                d.chunk_puts += 1;
                if d.fail_chunk_put == Some(d.chunk_puts) {
                    // Drop the chunk on the floor, like a proxy that died mid-request.
                    return StatusCode::SERVICE_UNAVAILABLE.into_response();
                }
            }
            let (completed, have) = {
                let (meta, total, data) = d.sessions.get_mut(&upload_id).unwrap();
                if !is_query {
                    let spec = range.strip_prefix("bytes ").unwrap();
                    let (span, _) = spec.split_once('/').unwrap();
                    let (start, _end) = span.split_once('-').unwrap();
                    assert_eq!(
                        start.parse::<u64>().unwrap(),
                        data.len() as u64,
                        "a chunk must resume exactly where Drive left off"
                    );
                    data.extend_from_slice(&body);
                }
                let have = data.len();
                let completed =
                    (have as u64 == *total).then(|| (meta.clone(), std::mem::take(data)));
                (completed, have)
            };
            if let Some((meta, data)) = completed {
                let id = format!("file-{}", d.files.len() + 1);
                let size = data.len();
                d.files.insert(id.clone(), (meta, data));
                return Json(serde_json::json!({ "id": id, "size": size.to_string() }))
                    .into_response();
            }
            if have == 0 {
                return StatusCode::PERMANENT_REDIRECT.into_response();
            }
            (
                StatusCode::PERMANENT_REDIRECT,
                [("range", format!("bytes=0-{}", have - 1))],
            )
                .into_response()
        }

        async fn get_file(
            State(d): State<Shared>,
            headers: HeaderMap,
            Path(id): Path<String>,
            Query(q): Query<HashMap<String, String>>,
        ) -> Response {
            let d = d.lock().unwrap();
            if !authorized(&d, &headers) {
                return StatusCode::UNAUTHORIZED.into_response();
            }
            let Some((meta, data)) = d.files.get(&id) else {
                return (
                    StatusCode::NOT_FOUND,
                    r#"{"error":{"code":404,"message":"File not found"}}"#,
                )
                    .into_response();
            };
            if q.get("alt").map(String::as_str) != Some("media") {
                return Json(serde_json::json!({ "id": id })).into_response();
            }
            let mime = meta["mimeType"]
                .as_str()
                .unwrap_or("application/octet-stream")
                .to_string();
            match headers.get("range").and_then(|v| v.to_str().ok()) {
                Some(r) => {
                    let (a, b) = r.strip_prefix("bytes=").unwrap().split_once('-').unwrap();
                    let a: usize = a.parse().unwrap();
                    let b: usize = if b.is_empty() {
                        data.len() - 1
                    } else {
                        b.parse::<usize>().unwrap().min(data.len() - 1)
                    };
                    (
                        StatusCode::PARTIAL_CONTENT,
                        [
                            ("content-type", mime),
                            ("content-range", format!("bytes {a}-{b}/{}", data.len())),
                        ],
                        data[a..=b].to_vec(),
                    )
                        .into_response()
                }
                None => ([("content-type", mime)], data.clone()).into_response(),
            }
        }

        async fn delete_file(
            State(d): State<Shared>,
            headers: HeaderMap,
            Path(id): Path<String>,
        ) -> StatusCode {
            let mut d = d.lock().unwrap();
            if !authorized(&d, &headers) {
                return StatusCode::UNAUTHORIZED;
            }
            match d.files.remove(&id) {
                Some(_) => StatusCode::NO_CONTENT,
                None => StatusCode::NOT_FOUND,
            }
        }

        async fn permissions(State(d): State<Shared>) -> StatusCode {
            d.lock().unwrap().saw_permissions_call = true;
            StatusCode::OK
        }

        pub async fn spawn() -> Shared {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let base = format!("http://{}", listener.local_addr().unwrap());
            let shared: Shared = Arc::new(Mutex::new(Drive {
                base,
                ..Default::default()
            }));
            let app = Router::new()
                .route("/token", post(token))
                .route("/drive/v3/files", get(list_files).post(create_file))
                .route("/drive/v3/files/{id}", get(get_file).delete(delete_file))
                .route("/drive/v3/files/{id}/permissions", post(permissions))
                .route("/upload/drive/v3/files", post(start_upload).put(put_chunk))
                // Drive takes 8 MiB chunks; axum's default body cap is 2 MiB.
                .layer(axum::extract::DefaultBodyLimit::max(64 * 1024 * 1024))
                .with_state(shared.clone());
            tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
            shared
        }
    }

    fn client_for(drive: &fake_drive::Shared) -> GoogleDriveClient {
        let base = drive.lock().unwrap().base.clone();
        let token_uri = format!("{base}/token");
        let cfg = GoogleDriveConfig::from_lookup(lookup(&[
            ("GOOGLE_DRIVE_CLIENT_ID", "id.apps.googleusercontent.com"),
            ("GOOGLE_DRIVE_CLIENT_SECRET", "secret"),
            ("GOOGLE_DRIVE_REFRESH_TOKEN", "1//refresh"),
            ("GOOGLE_DRIVE_TOKEN_URI", token_uri.as_str()),
            ("GOOGLE_DRIVE_API_BASE_URL", base.as_str()),
        ]))
        .unwrap()
        .unwrap();
        GoogleDriveClient::new(cfg)
    }

    #[tokio::test]
    async fn a_recording_round_trips_through_drive_and_survives_a_failed_chunk() {
        let drive = fake_drive::spawn().await;
        // The second chunk PUT fails once; the upload must ask Drive what it
        // has and continue from there instead of starting over.
        drive.lock().unwrap().fail_chunk_put = Some(2);
        let client = client_for(&drive);

        let bytes: Vec<u8> = (0..2 * UPLOAD_CHUNK_BYTES + 12_345)
            .map(|i| (i % 251) as u8)
            .collect();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("recording.mp4");
        std::fs::write(&path, &bytes).unwrap();

        let metadata = UploadMetadata {
            name: "Audit Course - 2026-10-01 18-00 UTC.mp4".into(),
            mime_type: "video/mp4".into(),
            description: Some("AulaLite class recording".into()),
            app_properties: [("aulalite_recording".to_string(), "r-1".to_string())].into(),
        };
        let (file, folder) = client.upload_file(&path, &metadata).await.unwrap();
        assert_eq!(file.size.as_deref(), Some(bytes.len().to_string().as_str()));
        assert_eq!(
            folder, "folder-1",
            "no folder configured: the app creates its own"
        );

        {
            let d = drive.lock().unwrap();
            let (meta, stored) = &d.files[&file.id];
            assert!(
                stored.as_slice() == bytes.as_slice(),
                "Drive holds the exact recording"
            );
            assert_eq!(meta["parents"][0], "folder-1");
            assert_eq!(meta["mimeType"], "video/mp4");
            assert_eq!(meta["copyRequiresWriterPermission"], true);
            assert_eq!(meta["appProperties"]["aulalite_recording"], "r-1");
            assert!(!d.saw_permissions_call, "the file must never be shared");
            assert_eq!(d.tokens_minted, 1, "the access token is cached");
            assert_eq!(d.chunk_puts, 4, "3 chunks + 1 retried");
        }

        // A fresh client (e.g. after a restart) finds the app folder again
        // instead of making a second one.
        std::fs::write(&path, b"second").unwrap();
        let (_, again) = client_for(&drive)
            .upload_file(&path, &metadata)
            .await
            .unwrap();
        assert_eq!(again, "folder-1");
        assert_eq!(drive.lock().unwrap().folders_created, 1);

        // Ranged reads come back as the exact bytes.
        let resp = client
            .open_media(&file.id, Some("bytes=100-199"))
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 206);
        let part = resp.bytes().await.unwrap();
        assert!(part.as_ref() == &bytes[100..200]);

        // Delete, and deleting again is not an error.
        client.delete_file(&file.id).await.unwrap();
        client.delete_file(&file.id).await.unwrap();
        assert!(matches!(
            client.open_media(&file.id, None).await,
            Err(DriveError::NotFound)
        ));
    }

    #[tokio::test]
    async fn a_configured_folder_is_used_as_is_and_bad_credentials_surface() {
        let drive = fake_drive::spawn().await;
        let base = drive.lock().unwrap().base.clone();
        let token_uri = format!("{base}/token");
        let cfg = GoogleDriveConfig::from_lookup(lookup(&[
            ("GOOGLE_DRIVE_CLIENT_ID", "id"),
            ("GOOGLE_DRIVE_CLIENT_SECRET", "wrong"),
            ("GOOGLE_DRIVE_REFRESH_TOKEN", "1//refresh"),
            ("GOOGLE_DRIVE_FOLDER_ID", "0AFixedFolder"),
            ("GOOGLE_DRIVE_TOKEN_URI", token_uri.as_str()),
            ("GOOGLE_DRIVE_API_BASE_URL", base.as_str()),
        ]))
        .unwrap()
        .unwrap();
        let client = GoogleDriveClient::new(cfg);
        assert_eq!(client.folder_id().await.unwrap(), "0AFixedFolder");
        match client.verify().await {
            Err(DriveError::Auth(message)) => {
                assert!(message.contains("invalid_grant"), "{message}");
                assert!(!message.contains("wrong"), "never echo a secret");
            }
            other => panic!("expected an auth error, got {other:?}"),
        }
    }

    #[test]
    fn error_bodies_are_summarised_without_dumping_the_payload() {
        let drive = r#"{"error":{"code":403,"message":"The user's Drive storage quota has been exceeded.","errors":[{"reason":"storageQuotaExceeded"}]}}"#;
        assert_eq!(
            describe_error_body(drive),
            "The user's Drive storage quota has been exceeded. (storageQuotaExceeded)"
        );
        let oauth =
            r#"{"error":"invalid_grant","error_description":"Token has been expired or revoked."}"#;
        assert_eq!(
            describe_error_body(oauth),
            "invalid_grant: Token has been expired or revoked."
        );
        assert_eq!(drive_query_literal("O'Brien \\ Co"), "O\\'Brien \\\\ Co");
    }
}
