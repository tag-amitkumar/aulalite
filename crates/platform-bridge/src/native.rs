// crates/platform-bridge/src/native.rs
#![cfg(not(target_arch = "wasm32"))]
//! Native (desktop/mobile) auth bridge.
//!
//! Mirrors the semantics of [`crate::web::WebBridge`] but talks directly to the
//! Firebase Identity Toolkit / Secure Token REST APIs using `reqwest`, instead
//! of going through the `aula.fb.*` JS bridge that only exists in the browser.
//!
//! Tokens are persisted to a JSON file under the OS config dir
//! (`<config>/aulalite/auth.json`). This is the MVP — no OS Keychain/Keystore.
//
// TODO(security): harden token persistence with the OS Keychain (macOS),
// Credential Manager (Windows), and Android Keystore / iOS Keychain on mobile.
// The current file-based store is fine for desktop dev and the mobile MVP but
// is not encrypted at rest.

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::{BridgeError, PlatformBridge};

/// Env var holding the publishable Firebase web API key (same key the web
/// bundle injects as `window.__AULALITE_FIREBASE_API_KEY__`).
const API_KEY_ENV: &str = "FIREBASE_WEB_API_KEY";

/// Refresh the id token when it is within this many seconds of expiry.
const EXPIRY_SKEW_SECS: u64 = 60;

impl From<reqwest::Error> for BridgeError {
    fn from(value: reqwest::Error) -> Self {
        BridgeError::Io(value.to_string())
    }
}

/// Persisted auth state. Written to `<config>/aulalite/auth.json` at sign-in
/// and refreshed in place when the id token nears expiry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TokenFile {
    pub id_token: String,
    pub refresh_token: String,
    /// Absolute unix expiry (seconds) of `id_token`.
    pub expires_at_unix: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TrustedDeviceFile {
    pub tokens_by_email: std::collections::BTreeMap<String, String>,
}

impl TokenFile {
    /// True when the id token is expired or within [`EXPIRY_SKEW_SECS`] of it,
    /// relative to `now_unix`.
    pub fn is_expired(&self, now_unix: u64) -> bool {
        self.expires_at_unix <= now_unix.saturating_add(EXPIRY_SKEW_SECS)
    }
}

/// Compute the absolute unix expiry from `expires_in` (seconds, as returned by
/// Firebase as a string) relative to `now_unix`. Unparseable values fall back
/// to a conservative 3600s.
pub fn compute_expires_at(now_unix: u64, expires_in: &str) -> u64 {
    let secs: u64 = expires_in.trim().parse().unwrap_or(3600);
    now_unix.saturating_add(secs)
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Native Firebase auth bridge. Stateless — all auth state lives in the token
/// file on disk, so the bridge can be constructed freely (`NativeBridge`).
pub struct NativeBridge;

impl NativeBridge {
    fn api_key() -> Result<String, BridgeError> {
        match std::env::var(API_KEY_ENV) {
            Ok(k) if !k.trim().is_empty() => Ok(k),
            _ => Err(BridgeError::Io(format!(
                "{API_KEY_ENV} is not set; native Firebase auth is unavailable"
            ))),
        }
    }

    /// `<config>/aulalite/auth.json`.
    fn token_path() -> Result<PathBuf, BridgeError> {
        let dirs = directories::ProjectDirs::from("com", "aulalite", "aulalite")
            .ok_or_else(|| BridgeError::Io("could not resolve OS config dir".into()))?;
        Ok(dirs.config_dir().join("auth.json"))
    }

    fn load_tokens() -> Result<Option<TokenFile>, BridgeError> {
        let path = Self::token_path()?;
        match std::fs::read(&path) {
            Ok(bytes) => {
                let tf: TokenFile = serde_json::from_slice(&bytes)
                    .map_err(|e| BridgeError::Io(format!("corrupt auth.json: {e}")))?;
                Ok(Some(tf))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(BridgeError::Io(e.to_string())),
        }
    }

    fn save_tokens(tf: &TokenFile) -> Result<(), BridgeError> {
        let path = Self::token_path()?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| BridgeError::Io(e.to_string()))?;
        }
        let json = serde_json::to_vec_pretty(tf).map_err(|e| BridgeError::Io(e.to_string()))?;
        std::fs::write(&path, json).map_err(|e| BridgeError::Io(e.to_string()))
    }

    fn clear_tokens() -> Result<(), BridgeError> {
        let path = Self::token_path()?;
        match std::fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(BridgeError::Io(e.to_string())),
        }
    }

    fn trusted_devices_path() -> Result<PathBuf, BridgeError> {
        let dirs = directories::ProjectDirs::from("com", "aulalite", "aulalite")
            .ok_or_else(|| BridgeError::Io("could not resolve OS config dir".into()))?;
        Ok(dirs.config_dir().join("mfa_trusted_devices.json"))
    }

    fn load_trusted_devices() -> Result<TrustedDeviceFile, BridgeError> {
        let path = Self::trusted_devices_path()?;
        match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|e| BridgeError::Io(format!("corrupt mfa_trusted_devices.json: {e}"))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(TrustedDeviceFile::default()),
            Err(e) => Err(BridgeError::Io(e.to_string())),
        }
    }

    fn save_trusted_devices(file: &TrustedDeviceFile) -> Result<(), BridgeError> {
        let path = Self::trusted_devices_path()?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| BridgeError::Io(e.to_string()))?;
        }
        let json = serde_json::to_vec_pretty(file).map_err(|e| BridgeError::Io(e.to_string()))?;
        std::fs::write(&path, json).map_err(|e| BridgeError::Io(e.to_string()))
    }

    pub fn persist_trusted_device_token(email: &str, token: &str) -> Result<(), BridgeError> {
        let mut file = Self::load_trusted_devices()?;
        file.tokens_by_email
            .insert(email.trim().to_ascii_lowercase(), token.to_string());
        Self::save_trusted_devices(&file)
    }

    pub fn trusted_device_token(email: &str) -> Result<Option<String>, BridgeError> {
        let file = Self::load_trusted_devices()?;
        Ok(file
            .tokens_by_email
            .get(&email.trim().to_ascii_lowercase())
            .filter(|v| !v.trim().is_empty())
            .cloned())
    }

    pub fn clear_trusted_device_token(email: &str) -> Result<(), BridgeError> {
        let mut file = Self::load_trusted_devices()?;
        file.tokens_by_email
            .remove(&email.trim().to_ascii_lowercase());
        Self::save_trusted_devices(&file)
    }

    fn clear_all_trusted_device_tokens() -> Result<(), BridgeError> {
        let path = Self::trusted_devices_path()?;
        match std::fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(BridgeError::Io(e.to_string())),
        }
    }

    /// Shared body for accounts:signInWithPassword / accounts:signUp. Persists
    /// the returned tokens and returns the id token.
    async fn password_flow(
        endpoint: &str,
        email: &str,
        password: &str,
    ) -> Result<String, BridgeError> {
        let api_key = Self::api_key()?;
        let url =
            format!("https://identitytoolkit.googleapis.com/v1/accounts:{endpoint}?key={api_key}");
        let body = serde_json::json!({
            "email": email,
            "password": password,
            "returnSecureToken": true,
        });
        let resp = reqwest::Client::new().post(&url).json(&body).send().await?;
        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            return Err(BridgeError::Io(format!("{status}: {text}")));
        }

        #[derive(Deserialize)]
        struct SignInResponse {
            #[serde(rename = "idToken")]
            id_token: String,
            #[serde(rename = "refreshToken")]
            refresh_token: String,
            #[serde(rename = "expiresIn")]
            expires_in: String,
        }
        let parsed: SignInResponse = resp
            .json()
            .await
            .map_err(|e| BridgeError::Io(format!("bad sign-in response: {e}")))?;

        let tf = TokenFile {
            id_token: parsed.id_token.clone(),
            refresh_token: parsed.refresh_token,
            expires_at_unix: compute_expires_at(now_unix(), &parsed.expires_in),
        };
        Self::save_tokens(&tf)?;
        Ok(parsed.id_token)
    }

    /// Exchange the persisted refresh token for a fresh id token via the Secure
    /// Token API, persist it, and return the new id token.
    async fn refresh(existing: &TokenFile) -> Result<String, BridgeError> {
        let api_key = Self::api_key()?;
        let url = format!("https://securetoken.googleapis.com/v1/token?key={api_key}");
        let resp = reqwest::Client::new()
            .post(&url)
            .form(&[
                ("grant_type", "refresh_token"),
                ("refresh_token", existing.refresh_token.as_str()),
            ])
            .send()
            .await?;
        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            return Err(BridgeError::Io(format!("refresh failed {status}: {text}")));
        }

        #[derive(Deserialize)]
        struct RefreshResponse {
            id_token: String,
            refresh_token: String,
            expires_in: String,
        }
        let parsed: RefreshResponse = resp
            .json()
            .await
            .map_err(|e| BridgeError::Io(format!("bad refresh response: {e}")))?;

        let tf = TokenFile {
            id_token: parsed.id_token.clone(),
            refresh_token: parsed.refresh_token,
            expires_at_unix: compute_expires_at(now_unix(), &parsed.expires_in),
        };
        Self::save_tokens(&tf)?;
        Ok(parsed.id_token)
    }
}

#[async_trait]
impl PlatformBridge for NativeBridge {
    async fn current_id_token(&self) -> Result<String, BridgeError> {
        let tf = match Self::load_tokens()? {
            Some(tf) => tf,
            None => return Err(BridgeError::Io("not signed in".into())),
        };
        if tf.is_expired(now_unix()) {
            Self::refresh(&tf).await
        } else {
            Ok(tf.id_token)
        }
    }

    async fn sign_in_email_password(
        &self,
        email: &str,
        password: &str,
    ) -> Result<String, BridgeError> {
        Self::password_flow("signInWithPassword", email, password).await
    }

    async fn sign_up_email_password(
        &self,
        email: &str,
        password: &str,
    ) -> Result<String, BridgeError> {
        Self::password_flow("signUp", email, password).await
    }

    async fn sign_out(&self) -> Result<(), BridgeError> {
        Self::clear_tokens()?;
        Self::clear_all_trusted_device_tokens()
    }

    async fn send_password_reset(&self, email: &str) -> Result<(), BridgeError> {
        let api_key = Self::api_key()?;
        let url =
            format!("https://identitytoolkit.googleapis.com/v1/accounts:sendOobCode?key={api_key}");
        let body = serde_json::json!({
            "requestType": "PASSWORD_RESET",
            "email": email,
        });
        let resp = reqwest::Client::new().post(&url).json(&body).send().await?;
        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            return Err(BridgeError::Io(format!("{status}: {text}")));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compute_expires_at_adds_seconds() {
        assert_eq!(compute_expires_at(1000, "3600"), 4600);
        // Whitespace tolerated.
        assert_eq!(compute_expires_at(1000, " 60 "), 1060);
    }

    #[test]
    fn compute_expires_at_defaults_on_garbage() {
        assert_eq!(compute_expires_at(0, "not-a-number"), 3600);
        assert_eq!(compute_expires_at(0, ""), 3600);
    }

    #[test]
    fn is_expired_respects_skew() {
        let tf = TokenFile {
            id_token: "id".into(),
            refresh_token: "rt".into(),
            expires_at_unix: 1000,
        };
        // Well before expiry → fresh.
        assert!(!tf.is_expired(500));
        // Within the 60s skew window → treated as expired.
        assert!(tf.is_expired(950));
        // Exactly at expiry → expired.
        assert!(tf.is_expired(1000));
        // Past expiry → expired.
        assert!(tf.is_expired(2000));
    }

    #[test]
    fn token_file_roundtrips_json() {
        let tf = TokenFile {
            id_token: "the-id-token".into(),
            refresh_token: "the-refresh-token".into(),
            expires_at_unix: 1_700_000_000,
        };
        let json = serde_json::to_string(&tf).unwrap();
        let back: TokenFile = serde_json::from_str(&json).unwrap();
        assert_eq!(tf, back);
        // Field names are stable (snake_case) so the file format is portable.
        assert!(json.contains("\"id_token\""));
        assert!(json.contains("\"refresh_token\""));
        assert!(json.contains("\"expires_at_unix\""));
    }

    #[test]
    fn trusted_device_file_roundtrips_json() {
        let mut file = TrustedDeviceFile::default();
        file.tokens_by_email
            .insert("ada@example.test".into(), "device-token".into());

        let json = serde_json::to_string(&file).unwrap();
        let back: TrustedDeviceFile = serde_json::from_str(&json).unwrap();
        assert_eq!(file, back);
        assert!(json.contains("\"tokens_by_email\""));
        assert!(json.contains("\"ada@example.test\""));
    }
}
