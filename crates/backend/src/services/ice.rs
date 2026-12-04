// crates/backend/src/services/ice.rs
//! ICE server discovery for WebRTC live sessions.
//!
//! WebRTC clients need a list of STUN/TURN servers to gather connectivity
//! candidates. STUN lets a peer discover its public-facing address so two peers
//! behind ordinary NATs can connect directly; TURN is a relay of last resort
//! for symmetric NATs / restrictive firewalls where a direct path is
//! impossible.
//!
//! This module builds the server list the backend hands to clients in the
//! go-live and join responses. It is pure + side-effect-free apart from reading
//! process env, so it is trivially unit-testable.
//!
//! Policy:
//!   * A public Google STUN server is ALWAYS included so the common
//!     direct-connect case works with zero ops setup (this mirrors the STUN
//!     default the wasm clients already hard-code, so behavior is unchanged
//!     when no TURN relay is configured).
//!   * A TURN entry is appended ONLY when `AULALITE_TURN_URL` is set. Its
//!     `AULALITE_TURN_USERNAME` / `AULALITE_TURN_CREDENTIAL` are optional
//!     (long-term-credential TURN servers need them; some deployments use
//!     other auth and leave them unset).
//!   * With a Cloudflare Realtime TURN key (`AULALITE_TURN_KEY_ID` +
//!     `AULALITE_TURN_API_TOKEN`), [`session_ice_servers`] instead mints
//!     short-lived TURN credentials from Cloudflare for every go-live and join,
//!     so the teacher's WHIP publisher and every WHEP viewer get a relay. The
//!     media server sits behind carrier-grade NAT and the Cloudflare Tunnel
//!     carries HTTP only, so a peer on another network has no media path
//!     without one.
//!
//! The serialized shape is the W3C `RTCIceServer` dictionary
//! (`{ urls, username?, credential? }`) so the client can feed the list
//! straight into `new RTCPeerConnection({ iceServers })` with no remapping.

use serde::{Deserialize, Serialize};

/// The default public STUN server. Kept in sync with the client-side fallback
/// in `features-courses`'s WHIP/WHEP modules.
pub const DEFAULT_STUN_URL: &str = "stun:stun.l.google.com:19302";

const ENV_TURN_URL: &str = "AULALITE_TURN_URL";
const ENV_TURN_USERNAME: &str = "AULALITE_TURN_USERNAME";
const ENV_TURN_CREDENTIAL: &str = "AULALITE_TURN_CREDENTIAL";

/// A single ICE server entry, serialized as the W3C `RTCIceServer` dictionary.
///
/// `urls` is always a list (the spec also allows a bare string, but a list is
/// universally accepted and keeps the type simple). `username` / `credential`
/// are omitted from the JSON when absent so a STUN-only entry stays clean.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IceServer {
    pub urls: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub username: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub credential: Option<String>,
}

impl IceServer {
    /// A STUN entry (no credentials).
    pub fn stun(url: impl Into<String>) -> Self {
        Self {
            urls: vec![url.into()],
            username: None,
            credential: None,
        }
    }

    /// A TURN entry with optional long-term credentials.
    pub fn turn(
        url: impl Into<String>,
        username: Option<String>,
        credential: Option<String>,
    ) -> Self {
        Self {
            urls: vec![url.into()],
            username,
            credential,
        }
    }
}

/// Build the ICE server list from the process environment.
///
/// Always returns at least the public STUN default; appends a TURN entry when
/// `AULALITE_TURN_URL` is set (with optional username/credential).
pub fn ice_servers() -> Vec<IceServer> {
    from_env(|k| std::env::var(k).ok())
}

/// Testable core: `lookup` resolves an env var name to its value. Pulled out so
/// unit tests can drive it without touching the real process environment (which
/// is global and racy across parallel tests).
fn from_env(lookup: impl Fn(&str) -> Option<String>) -> Vec<IceServer> {
    let mut servers = vec![IceServer::stun(DEFAULT_STUN_URL)];

    // A TURN URL with only whitespace is treated as unset.
    if let Some(turn_url) = lookup(ENV_TURN_URL).filter(|s| !s.trim().is_empty()) {
        let username = lookup(ENV_TURN_USERNAME).filter(|s| !s.trim().is_empty());
        let credential = lookup(ENV_TURN_CREDENTIAL).filter(|s| !s.trim().is_empty());
        servers.push(IceServer::turn(
            turn_url.trim().to_string(),
            username,
            credential,
        ));
    }

    servers
}

const ENV_TURN_KEY_ID: &str = "AULALITE_TURN_KEY_ID";
const ENV_TURN_API_TOKEN: &str = "AULALITE_TURN_API_TOKEN";
const ENV_TURN_TTL_SECONDS: &str = "AULALITE_TURN_TTL_SECONDS";
const DEFAULT_TURN_TTL_SECS: u64 = 86_400;
const MIN_TURN_TTL_SECS: u64 = 600;
const CLOUDFLARE_TURN_KEYS_URL: &str = "https://rtc.live.cloudflare.com/v1/turn/keys";

/// Minted Cloudflare credentials, reused until half their lifetime has passed
/// so every client is handed a relay that stays valid for at least TTL/2.
struct CachedTurn {
    servers: Vec<IceServer>,
    refresh_after: std::time::Instant,
    expires_at: std::time::Instant,
}

static TURN_CACHE: std::sync::OnceLock<tokio::sync::Mutex<Option<CachedTurn>>> =
    std::sync::OnceLock::new();
static TURN_HTTP: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();

/// ICE servers for a go-live (WHIP publisher) or join (WHEP viewer) response.
///
/// With a Cloudflare Realtime TURN key configured, returns the STUN default
/// followed by freshly minted (cached) Cloudflare STUN/TURN entries. Without a
/// key, or when minting fails and no still-valid credentials are cached, this
/// is exactly [`ice_servers`].
pub async fn session_ice_servers() -> Vec<IceServer> {
    let lookup = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
    let (Some(key_id), Some(api_token)) = (lookup(ENV_TURN_KEY_ID), lookup(ENV_TURN_API_TOKEN))
    else {
        return ice_servers();
    };
    let ttl = lookup(ENV_TURN_TTL_SECONDS)
        .and_then(|v| v.trim().parse::<u64>().ok())
        .map(|t| t.max(MIN_TURN_TTL_SECS))
        .unwrap_or(DEFAULT_TURN_TTL_SECS);

    let cache = TURN_CACHE.get_or_init(|| tokio::sync::Mutex::new(None));
    let mut cached = cache.lock().await;
    let now = std::time::Instant::now();
    if let Some(c) = cached.as_ref().filter(|c| now < c.refresh_after) {
        return with_stun_default(c.servers.clone());
    }

    match mint_cloudflare_turn(key_id.trim(), api_token.trim(), ttl).await {
        Ok(servers) => {
            tracing::info!(
                ttl_secs = ttl,
                entries = servers.len(),
                "minted Cloudflare TURN credentials for WebRTC clients"
            );
            *cached = Some(CachedTurn {
                servers: servers.clone(),
                refresh_after: now + std::time::Duration::from_secs(ttl / 2),
                expires_at: now + std::time::Duration::from_secs(ttl),
            });
            with_stun_default(servers)
        }
        Err(error) => {
            // A failed refresh keeps serving credentials that are still valid.
            if let Some(c) = cached.as_ref().filter(|c| now < c.expires_at) {
                tracing::warn!(%error, "Cloudflare TURN refresh failed; reusing cached credentials");
                return with_stun_default(c.servers.clone());
            }
            tracing::warn!(%error, "Cloudflare TURN credentials unavailable; clients get no relay");
            ice_servers()
        }
    }
}

fn with_stun_default(minted: Vec<IceServer>) -> Vec<IceServer> {
    let mut servers = vec![IceServer::stun(DEFAULT_STUN_URL)];
    servers.extend(minted);
    servers
}

/// One `generate-ice-servers` call. Errors never include the key id, the API
/// token or the response body.
async fn mint_cloudflare_turn(
    key_id: &str,
    api_token: &str,
    ttl_secs: u64,
) -> Result<Vec<IceServer>, String> {
    let client = TURN_HTTP.get_or_init(|| {
        reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(5))
            .build()
            .unwrap_or_default()
    });
    let response = client
        .post(format!(
            "{CLOUDFLARE_TURN_KEYS_URL}/{key_id}/credentials/generate-ice-servers"
        ))
        .bearer_auth(api_token)
        .json(&serde_json::json!({ "ttl": ttl_secs }))
        .send()
        .await
        .map_err(|e| {
            format!(
                "request failed (timeout={}, connect={})",
                e.is_timeout(),
                e.is_connect()
            )
        })?;
    let status = response.status();
    if !status.is_success() {
        return Err(format!("Cloudflare answered HTTP {}", status.as_u16()));
    }
    let body = response
        .text()
        .await
        .map_err(|_| "unreadable response body".to_string())?;
    parse_cloudflare_ice_servers(&body)
}

/// Parse a `generate-ice-servers` response: `{"iceServers": [{urls}, {urls,
/// username, credential}]}` (the older endpoint returned one object). URLs on
/// port 53 are dropped: Cloudflare documents that browsers block that port, so
/// those candidates only time out.
fn parse_cloudflare_ice_servers(body: &str) -> Result<Vec<IceServer>, String> {
    let value: serde_json::Value =
        serde_json::from_str(body).map_err(|_| "response is not JSON".to_string())?;
    let entries: Vec<IceServer> = match value.get("iceServers") {
        Some(serde_json::Value::Array(list)) => list.iter().filter_map(ice_entry).collect(),
        Some(entry @ serde_json::Value::Object(_)) => ice_entry(entry).into_iter().collect(),
        _ => Vec::new(),
    };
    if !entries
        .iter()
        .any(|s| s.username.is_some() && s.credential.is_some())
    {
        return Err("response carried no TURN credentials".to_string());
    }
    Ok(entries)
}

fn ice_entry(entry: &serde_json::Value) -> Option<IceServer> {
    let urls: Vec<String> = match entry.get("urls") {
        Some(serde_json::Value::String(url)) => vec![url.clone()],
        Some(serde_json::Value::Array(list)) => list
            .iter()
            .filter_map(|u| u.as_str().map(str::to_string))
            .collect(),
        _ => Vec::new(),
    };
    let urls: Vec<String> = urls.into_iter().filter(|u| !uses_port_53(u)).collect();
    if urls.is_empty() {
        return None;
    }
    let text = |key: &str| {
        entry
            .get(key)
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    Some(IceServer {
        urls,
        username: text("username"),
        credential: text("credential"),
    })
}

fn uses_port_53(url: &str) -> bool {
    url.split('?').next().is_some_and(|base| base.ends_with(":53"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_cloudflare_ice_servers_and_drops_port_53() {
        let body = r#"{"iceServers":[
            {"urls":["stun:stun.cloudflare.com:3478","stun:stun.cloudflare.com:53"]},
            {"urls":["turn:turn.cloudflare.com:3478?transport=udp",
                     "turn:turn.cloudflare.com:53?transport=udp",
                     "turns:turn.cloudflare.com:443?transport=tcp"],
             "username":"u","credential":"c"}]}"#;
        let servers = parse_cloudflare_ice_servers(body).unwrap();
        assert_eq!(servers.len(), 2);
        assert_eq!(servers[0].urls, vec!["stun:stun.cloudflare.com:3478"]);
        assert!(servers[0].username.is_none());
        assert_eq!(
            servers[1].urls,
            vec![
                "turn:turn.cloudflare.com:3478?transport=udp",
                "turns:turn.cloudflare.com:443?transport=tcp"
            ]
        );
        assert_eq!(servers[1].username.as_deref(), Some("u"));
        assert_eq!(servers[1].credential.as_deref(), Some("c"));
    }

    #[test]
    fn cloudflare_response_without_credentials_is_rejected() {
        let body = r#"{"iceServers":[{"urls":["stun:stun.cloudflare.com:3478"]}]}"#;
        assert!(parse_cloudflare_ice_servers(body).is_err());
        assert!(parse_cloudflare_ice_servers("not json").is_err());
    }

    #[test]
    fn accepts_the_older_single_object_shape() {
        let body = r#"{"iceServers":{"urls":"turn:turn.cloudflare.com:3478","username":"u","credential":"c"}}"#;
        let servers = parse_cloudflare_ice_servers(body).unwrap();
        assert_eq!(servers.len(), 1);
        assert_eq!(servers[0].urls, vec!["turn:turn.cloudflare.com:3478"]);
    }
    use std::collections::HashMap;

    fn lookup_from<'a>(map: &'a HashMap<&str, &str>) -> impl Fn(&str) -> Option<String> + 'a {
        move |k| map.get(k).map(|v| v.to_string())
    }

    #[test]
    fn stun_only_when_no_turn_configured() {
        let env: HashMap<&str, &str> = HashMap::new();
        let servers = from_env(lookup_from(&env));
        assert_eq!(servers.len(), 1);
        assert_eq!(servers[0].urls, vec![DEFAULT_STUN_URL.to_string()]);
        assert!(servers[0].username.is_none());
        assert!(servers[0].credential.is_none());
    }

    #[test]
    fn appends_turn_with_credentials() {
        let env = HashMap::from([
            (ENV_TURN_URL, "turn:turn.example.com:3478"),
            (ENV_TURN_USERNAME, "alice"),
            (ENV_TURN_CREDENTIAL, "s3cret"),
        ]);
        let servers = from_env(lookup_from(&env));
        assert_eq!(servers.len(), 2);
        // STUN default still first.
        assert_eq!(servers[0].urls, vec![DEFAULT_STUN_URL.to_string()]);
        // TURN appended with creds.
        assert_eq!(
            servers[1].urls,
            vec!["turn:turn.example.com:3478".to_string()]
        );
        assert_eq!(servers[1].username.as_deref(), Some("alice"));
        assert_eq!(servers[1].credential.as_deref(), Some("s3cret"));
    }

    #[test]
    fn turn_without_credentials_is_allowed() {
        let env = HashMap::from([(ENV_TURN_URL, "turn:turn.example.com:3478")]);
        let servers = from_env(lookup_from(&env));
        assert_eq!(servers.len(), 2);
        assert!(servers[1].username.is_none());
        assert!(servers[1].credential.is_none());
    }

    #[test]
    fn blank_turn_url_is_treated_as_unset() {
        let env = HashMap::from([(ENV_TURN_URL, "   ")]);
        let servers = from_env(lookup_from(&env));
        assert_eq!(servers.len(), 1, "blank TURN url must not add an entry");
    }

    #[test]
    fn turn_url_is_trimmed() {
        let env = HashMap::from([(ENV_TURN_URL, "  turn:turn.example.com:3478  ")]);
        let servers = from_env(lookup_from(&env));
        assert_eq!(
            servers[1].urls,
            vec!["turn:turn.example.com:3478".to_string()]
        );
    }

    #[test]
    fn serializes_to_rtc_ice_server_shape() {
        // STUN-only entry: username/credential omitted from JSON.
        let stun = IceServer::stun(DEFAULT_STUN_URL);
        let v = serde_json::to_value(&stun).unwrap();
        assert_eq!(v["urls"], serde_json::json!([DEFAULT_STUN_URL]));
        assert!(v.get("username").is_none(), "username must be omitted: {v}");
        assert!(
            v.get("credential").is_none(),
            "credential must be omitted: {v}"
        );

        // TURN entry with creds: all three fields present.
        let turn = IceServer::turn(
            "turn:turn.example.com:3478",
            Some("alice".into()),
            Some("s3cret".into()),
        );
        let v = serde_json::to_value(&turn).unwrap();
        assert_eq!(v["urls"], serde_json::json!(["turn:turn.example.com:3478"]));
        assert_eq!(v["username"], "alice");
        assert_eq!(v["credential"], "s3cret");
    }
}
