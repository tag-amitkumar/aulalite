#![cfg(not(target_arch = "wasm32"))]

use crate::BridgeError;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

pub const TOKEN_STORE_ENV: &str = "AULALITE_TOKEN_STORE";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TokenFile {
    pub id_token: String,
    pub refresh_token: String,
    pub expires_at_unix: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TrustedDeviceFile {
    pub tokens_by_email: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenStoreMode {
    Auto,
    Secure,
    DevFile,
}

impl TokenStoreMode {
    pub fn parse(raw: Option<&str>) -> Result<Self, BridgeError> {
        match raw.map(str::trim).filter(|value| !value.is_empty()) {
            None => Ok(Self::Auto),
            Some("auto") => Ok(Self::Auto),
            Some("secure") => Ok(Self::Secure),
            Some("dev-file") => Ok(Self::DevFile),
            Some(other) => Err(BridgeError::Io(format!(
                "invalid {TOKEN_STORE_ENV} value '{other}'; expected secure, dev-file, or auto"
            ))),
        }
    }

    pub fn resolve(self, cfg_test: bool) -> Self {
        match self {
            Self::Auto if cfg_test => Self::DevFile,
            Self::Auto => Self::Secure,
            explicit => explicit,
        }
    }
}

pub trait TokenStore: Send + Sync {
    fn load_primary(&self) -> Result<Option<TokenFile>, BridgeError>;
    fn save_primary(&self, tokens: &TokenFile) -> Result<(), BridgeError>;
    fn clear_primary(&self) -> Result<(), BridgeError>;
    fn trusted_device_token(&self, email: &str) -> Result<Option<String>, BridgeError>;
    fn persist_trusted_device_token(&self, email: &str, token: &str) -> Result<(), BridgeError>;
    fn clear_trusted_device_token(&self, email: &str) -> Result<(), BridgeError>;
    fn clear_all_trusted_device_tokens(&self) -> Result<(), BridgeError>;
}

#[derive(Debug, Clone)]
pub struct DevFileTokenStore {
    auth_path: PathBuf,
    trusted_devices_path: PathBuf,
}

impl DevFileTokenStore {
    pub fn new(auth_path: PathBuf, trusted_devices_path: PathBuf) -> Self {
        Self {
            auth_path,
            trusted_devices_path,
        }
    }
}

fn normalize_email(email: &str) -> String {
    email.trim().to_ascii_lowercase()
}

fn load_json<T>(path: &PathBuf, missing: T, corrupt_label: &str) -> Result<T, BridgeError>
where
    T: serde::de::DeserializeOwned,
{
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map_err(|e| BridgeError::Io(format!("corrupt {corrupt_label}: {e}"))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(missing),
        Err(e) => Err(BridgeError::Io(e.to_string())),
    }
}

fn save_json<T>(path: &PathBuf, value: &T) -> Result<(), BridgeError>
where
    T: serde::Serialize,
{
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| BridgeError::Io(e.to_string()))?;
    }
    let json = serde_json::to_vec_pretty(value).map_err(|e| BridgeError::Io(e.to_string()))?;
    std::fs::write(path, json).map_err(|e| BridgeError::Io(e.to_string()))
}

fn remove_file_if_present(path: &PathBuf) -> Result<(), BridgeError> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(BridgeError::Io(e.to_string())),
    }
}

impl TokenStore for DevFileTokenStore {
    fn load_primary(&self) -> Result<Option<TokenFile>, BridgeError> {
        load_json(&self.auth_path, None::<TokenFile>, "auth.json")
    }

    fn save_primary(&self, tokens: &TokenFile) -> Result<(), BridgeError> {
        save_json(&self.auth_path, tokens)
    }

    fn clear_primary(&self) -> Result<(), BridgeError> {
        remove_file_if_present(&self.auth_path)
    }

    fn trusted_device_token(&self, email: &str) -> Result<Option<String>, BridgeError> {
        let file: TrustedDeviceFile = load_json(
            &self.trusted_devices_path,
            TrustedDeviceFile::default(),
            "mfa_trusted_devices.json",
        )?;
        Ok(file
            .tokens_by_email
            .get(&normalize_email(email))
            .filter(|token| !token.trim().is_empty())
            .cloned())
    }

    fn persist_trusted_device_token(&self, email: &str, token: &str) -> Result<(), BridgeError> {
        let mut file: TrustedDeviceFile = load_json(
            &self.trusted_devices_path,
            TrustedDeviceFile::default(),
            "mfa_trusted_devices.json",
        )?;
        file.tokens_by_email
            .insert(normalize_email(email), token.to_string());
        save_json(&self.trusted_devices_path, &file)
    }

    fn clear_trusted_device_token(&self, email: &str) -> Result<(), BridgeError> {
        let mut file: TrustedDeviceFile = load_json(
            &self.trusted_devices_path,
            TrustedDeviceFile::default(),
            "mfa_trusted_devices.json",
        )?;
        file.tokens_by_email.remove(&normalize_email(email));
        save_json(&self.trusted_devices_path, &file)
    }

    fn clear_all_trusted_device_tokens(&self) -> Result<(), BridgeError> {
        remove_file_if_present(&self.trusted_devices_path)
    }
}

#[derive(Debug, Clone)]
pub struct SecureTokenStore;

impl SecureTokenStore {
    pub fn new() -> Result<Self, BridgeError> {
        Err(BridgeError::Io("secure token store unavailable".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_tokens() -> TokenFile {
        TokenFile {
            id_token: "id-token".into(),
            refresh_token: "refresh-token".into(),
            expires_at_unix: 1_800_000_000,
        }
    }

    #[test]
    fn token_store_mode_parse_accepts_known_values() {
        assert_eq!(TokenStoreMode::parse(None).unwrap(), TokenStoreMode::Auto);
        assert_eq!(TokenStoreMode::parse(Some("")).unwrap(), TokenStoreMode::Auto);
        assert_eq!(
            TokenStoreMode::parse(Some("auto")).unwrap(),
            TokenStoreMode::Auto
        );
        assert_eq!(
            TokenStoreMode::parse(Some("secure")).unwrap(),
            TokenStoreMode::Secure
        );
        assert_eq!(
            TokenStoreMode::parse(Some("dev-file")).unwrap(),
            TokenStoreMode::DevFile
        );
    }

    #[test]
    fn token_store_mode_parse_rejects_unknown_values() {
        let err = TokenStoreMode::parse(Some("plaintext"))
            .unwrap_err()
            .to_string();
        assert!(err.contains("invalid AULALITE_TOKEN_STORE value"), "{err}");
    }

    #[test]
    fn token_store_mode_auto_is_secure_outside_tests() {
        assert_eq!(TokenStoreMode::Auto.resolve(false), TokenStoreMode::Secure);
        assert_eq!(TokenStoreMode::Auto.resolve(true), TokenStoreMode::DevFile);
        assert_eq!(
            TokenStoreMode::DevFile.resolve(false),
            TokenStoreMode::DevFile
        );
    }

    #[test]
    fn dev_file_store_roundtrips_primary_tokens() {
        let dir = tempfile::tempdir().unwrap();
        let store = DevFileTokenStore::new(
            dir.path().join("auth.json"),
            dir.path().join("mfa_trusted_devices.json"),
        );

        assert_eq!(store.load_primary().unwrap(), None);
        store.save_primary(&sample_tokens()).unwrap();
        assert_eq!(store.load_primary().unwrap(), Some(sample_tokens()));
        store.clear_primary().unwrap();
        assert_eq!(store.load_primary().unwrap(), None);
    }

    #[test]
    fn dev_file_store_roundtrips_trusted_device_tokens() {
        let dir = tempfile::tempdir().unwrap();
        let store = DevFileTokenStore::new(
            dir.path().join("auth.json"),
            dir.path().join("mfa_trusted_devices.json"),
        );

        assert_eq!(
            store.trusted_device_token("ADA@EXAMPLE.TEST").unwrap(),
            None
        );
        store
            .persist_trusted_device_token("  ADA@EXAMPLE.TEST  ", "device-token")
            .unwrap();
        assert_eq!(
            store.trusted_device_token("ada@example.test").unwrap(),
            Some("device-token".into())
        );
        store.clear_trusted_device_token("ada@example.test").unwrap();
        assert_eq!(store.trusted_device_token("ada@example.test").unwrap(), None);
    }

    #[test]
    fn secure_store_unavailable_error_is_stable_on_unsupported_test_target() {
        #[cfg(not(any(
            windows,
            target_os = "macos",
            target_os = "ios",
            target_os = "linux",
            target_os = "android"
        )))]
        {
            let err = SecureTokenStore::new().unwrap_err().to_string();
            assert!(err.contains("secure token store unavailable"), "{err}");
        }
    }
}
