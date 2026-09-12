use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use jsonwebtoken::DecodingKey;
use tokio::sync::{Mutex, RwLock};

#[derive(Debug, thiserror::Error)]
pub enum JwksError {
    #[error("http: {0}")]
    Http(#[from] reqwest::Error),
    #[error("response: {0}")]
    Response(#[from] crate::services::bounded_http::BoundedJsonError),
    #[error("invalid key data: {0}")]
    KeyData(String),
    #[error("kid not found")]
    KidNotFound,
}

#[derive(Clone)]
pub struct JwksCache {
    inner: Arc<RwLock<Inner>>,
    refresh_lock: Arc<Mutex<()>>,
    url: String,
    ttl: Duration,
    /// Behind a lock so a long-lived cache can take a freshly built client on
    /// each refresh (see [`JwksCache::set_client`]).
    http: Arc<RwLock<reqwest::Client>>,
}

struct Inner {
    keys: HashMap<String, DecodingKey>,
    fetched_at: Option<Instant>,
}

enum CacheLookup {
    Hit(DecodingKey),
    FreshMiss,
    Stale,
}

impl JwksCache {
    pub fn new(url: impl Into<String>, ttl: Duration) -> Self {
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(10))
            .build()
            .expect("static Firebase JWKS HTTP client configuration must be valid");
        Self::with_client(url, ttl, http)
    }

    /// Construct a cache with a caller-supplied client. Tenant-configurable
    /// OIDC endpoints use this to inject a DNS-pinned, private-network-safe
    /// client while Firebase uses the bounded default above.
    pub fn with_client(url: impl Into<String>, ttl: Duration, http: reqwest::Client) -> Self {
        Self {
            inner: Arc::new(RwLock::new(Inner {
                keys: HashMap::new(),
                fetched_at: None,
            })),
            refresh_lock: Arc::new(Mutex::new(())),
            url: url.into(),
            ttl,
            http: Arc::new(RwLock::new(http)),
        }
    }

    /// Replace the client used for the NEXT refresh. Tenant-configurable OIDC
    /// endpoints rebuild a DNS-pinned client immediately before each use; a
    /// cache that outlives one request must take the fresh one rather than
    /// freeze the pinned address for the life of the cache.
    pub async fn set_client(&self, http: reqwest::Client) {
        *self.http.write().await = http;
    }

    pub async fn key_for_kid(&self, kid: &str) -> Result<DecodingKey, JwksError> {
        match self.lookup(kid).await {
            CacheLookup::Hit(key) => return Ok(key),
            CacheLookup::FreshMiss => return Err(JwksError::KidNotFound),
            CacheLookup::Stale => {}
        }

        // One upstream refresh per cache expiry. This also prevents an
        // attacker-controlled random `kid` from turning every token attempt
        // into a JWKS request while a fresh key set is already cached.
        let _refresh_guard = self.refresh_lock.lock().await;
        match self.lookup(kid).await {
            CacheLookup::Hit(key) => return Ok(key),
            CacheLookup::FreshMiss => return Err(JwksError::KidNotFound),
            CacheLookup::Stale => {}
        }
        self.refresh().await?;
        match self.lookup(kid).await {
            CacheLookup::Hit(key) => Ok(key),
            CacheLookup::FreshMiss | CacheLookup::Stale => Err(JwksError::KidNotFound),
        }
    }

    async fn lookup(&self, kid: &str) -> CacheLookup {
        let cache = self.inner.read().await;
        if cache.fetched_at.is_none_or(|t| t.elapsed() > self.ttl) {
            return CacheLookup::Stale;
        }

        cache
            .keys
            .get(kid)
            .cloned()
            .map(CacheLookup::Hit)
            .unwrap_or(CacheLookup::FreshMiss)
    }

    async fn refresh(&self) -> Result<(), JwksError> {
        let http = self.http.read().await.clone();
        let response = http.get(&self.url).send().await?.error_for_status()?;
        let response: JwkSet = crate::services::bounded_http::json(response, 1024 * 1024).await?;
        let keys = usable_keys(response);
        if keys.is_empty() {
            return Err(JwksError::KeyData("no usable RSA keys".into()));
        }

        let mut cache = self.inner.write().await;
        cache.keys = keys;
        cache.fetched_at = Some(Instant::now());
        Ok(())
    }
}

/// Turn a fetched key set into decoding keys, skipping every entry that is not
/// a usable RSA key. A single EC/OKP entry, a missing `kid`, or one malformed
/// modulus must not discard the remaining (good) keys: doing so would leave the
/// cache empty and fail every token verification until the IdP is fixed.
fn usable_keys(set: JwkSet) -> HashMap<String, DecodingKey> {
    let mut keys = HashMap::new();
    for jwk in set.keys {
        if jwk.kty.as_deref() != Some("RSA") {
            continue;
        }
        let Some(kid) = jwk.kid else {
            tracing::debug!("skipping JWKS entry without a kid");
            continue;
        };
        let (Some(n), Some(e)) = (jwk.n, jwk.e) else {
            tracing::debug!(%kid, "skipping JWKS entry missing RSA components");
            continue;
        };
        match DecodingKey::from_rsa_components(&n, &e) {
            Ok(key) => {
                keys.insert(kid, key);
            }
            Err(err) => {
                tracing::debug!(%kid, error = %err, "skipping unusable JWKS RSA entry");
            }
        }
    }
    keys
}

#[derive(serde::Deserialize)]
struct JwkSet {
    keys: Vec<Jwk>,
}

#[derive(serde::Deserialize)]
struct Jwk {
    #[serde(default)]
    kid: Option<String>,
    #[serde(default)]
    kty: Option<String>,
    #[serde(default)]
    n: Option<String>,
    #[serde(default)]
    e: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::{usable_keys, JwkSet, JwksCache, JwksError};
    use std::time::{Duration, Instant};

    #[tokio::test]
    async fn empty_cache_returns_error_when_refresh_fails() {
        let cache = JwksCache::new("http://127.0.0.1:1/jwks", Duration::from_secs(60));
        let result = cache.key_for_kid("nope").await;

        assert!(
            result.is_err(),
            "expected error from unreachable JWKS endpoint"
        );
    }

    #[tokio::test]
    async fn fresh_unknown_kid_does_not_hit_the_network() {
        let cache = JwksCache::new("http://127.0.0.1:1/jwks", Duration::from_secs(60));
        cache.inner.write().await.fetched_at = Some(Instant::now());

        let result = cache.key_for_kid("attacker-random-kid").await;
        assert!(matches!(result, Err(JwksError::KidNotFound)));
    }

    #[test]
    fn unusable_entries_are_skipped_instead_of_discarding_the_whole_set() {
        // `n` is the RFC 7517 A.1 example 2048-bit modulus. It must be a REAL
        // modulus: `DecodingKey::from_rsa_components` does not merely
        // base64-decode, it constructs the public key, so a short or malformed
        // value is rejected and the entry would be skipped like the bad ones.
        let set: JwkSet = serde_json::from_str(
            r#"{"keys":[
                {"kty":"EC","crv":"P-256","x":"abc","y":"def"},
                {"kid":"no-components","kty":"RSA"},
                {"kid":"bad-base64","kty":"RSA","n":"!!!not base64!!!","e":"AQAB"},
                {"kid":"good","kty":"RSA","n":"0vx7agoebGcQSuuPiLJXZptN9nndrQmbXEps2aiAFbWhM78LhWx4cbbfAAtVT86zwu1RK7aPFFxuhDR1L6tSoc_BJECPebWKRXjBZCiFV4n3oknjhMstn64tZ_2W-5JsGY4Hc5n9yBXArwl93lqt7_RN5w6Cf0h4QyQ5v-65YGjQR0_FDW2QvzqY368QQMicAtaSqzs8KJZgnYb9c7d0zgdAZHzu6qMQvRL5hajrn1n91CbOpbISD08qNLyrdkt-bFTWhAI4vMQFh6WeZu0fM4lFd2NcRwr3XPksINHaQ-G_xBniIqbw0Ls1jF44-csFCur-kEgU8awapJzKnqDKgw","e":"AQAB"}
            ]}"#,
        )
        .expect("a kid-less EC entry must not fail the whole document");

        let keys = usable_keys(set);
        assert_eq!(keys.len(), 1, "only the well-formed RSA key is usable");
        assert!(keys.contains_key("good"));
    }
}
