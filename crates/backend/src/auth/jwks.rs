use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use jsonwebtoken::DecodingKey;
use tokio::sync::RwLock;

#[derive(Debug, thiserror::Error)]
pub enum JwksError {
    #[error("http: {0}")]
    Http(#[from] reqwest::Error),
    #[error("invalid key data: {0}")]
    KeyData(String),
    #[error("kid not found")]
    KidNotFound,
}

#[derive(Clone)]
pub struct JwksCache {
    inner: Arc<RwLock<Inner>>,
    url: String,
    ttl: Duration,
    http: reqwest::Client,
}

struct Inner {
    keys: HashMap<String, DecodingKey>,
    fetched_at: Option<Instant>,
}

impl JwksCache {
    pub fn new(url: impl Into<String>, ttl: Duration) -> Self {
        Self {
            inner: Arc::new(RwLock::new(Inner {
                keys: HashMap::new(),
                fetched_at: None,
            })),
            url: url.into(),
            ttl,
            http: reqwest::Client::new(),
        }
    }

    pub async fn key_for_kid(&self, kid: &str) -> Result<DecodingKey, JwksError> {
        if let Some(key) = self.cached(kid).await {
            return Ok(key);
        }

        self.refresh().await?;
        self.cached(kid).await.ok_or(JwksError::KidNotFound)
    }

    async fn cached(&self, kid: &str) -> Option<DecodingKey> {
        let cache = self.inner.read().await;
        if cache.fetched_at.map_or(true, |t| t.elapsed() > self.ttl) {
            return None;
        }

        cache.keys.get(kid).cloned()
    }

    async fn refresh(&self) -> Result<(), JwksError> {
        let response: JwkSet = self
            .http
            .get(&self.url)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        let mut keys = HashMap::new();

        for jwk in response.keys {
            if jwk.kty != "RSA" {
                continue;
            }
            let n = jwk
                .n
                .ok_or_else(|| JwksError::KeyData("missing n".into()))?;
            let e = jwk
                .e
                .ok_or_else(|| JwksError::KeyData("missing e".into()))?;
            let key = DecodingKey::from_rsa_components(&n, &e)
                .map_err(|err| JwksError::KeyData(err.to_string()))?;
            keys.insert(jwk.kid, key);
        }

        let mut cache = self.inner.write().await;
        cache.keys = keys;
        cache.fetched_at = Some(Instant::now());
        Ok(())
    }
}

#[derive(serde::Deserialize)]
struct JwkSet {
    keys: Vec<Jwk>,
}

#[derive(serde::Deserialize)]
struct Jwk {
    kid: String,
    kty: String,
    n: Option<String>,
    e: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::JwksCache;
    use std::time::Duration;

    #[tokio::test]
    async fn empty_cache_returns_error_when_refresh_fails() {
        let cache = JwksCache::new("http://127.0.0.1:1/jwks", Duration::from_secs(60));
        let result = cache.key_for_kid("nope").await;

        assert!(
            result.is_err(),
            "expected error from unreachable JWKS endpoint"
        );
    }
}
