// crates/features-courses/src/api.rs
//! Tiny HTTP helper. The Firebase ID token is read from a context provider
//! that the auth flow sets at sign-in. The base URL defaults to "" so
//! paths like "/v1/courses" hit same-origin (works for `dx serve` and Dokploy).

use serde::{de::DeserializeOwned, Serialize};

#[derive(Debug, Clone, PartialEq)]
pub struct ApiContext {
    pub base_url: String,
    pub id_token: String,
}

#[derive(Debug)]
pub enum ApiError {
    Network(String),
    Status(u16, String),
    Decode(String),
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ApiError::Network(msg) => write!(f, "network: {msg}"),
            ApiError::Status(code, body) => write!(f, "status {code}: {body}"),
            ApiError::Decode(msg) => write!(f, "decode: {msg}"),
        }
    }
}

#[cfg(target_arch = "wasm32")]
mod web_impl {
    use super::*;
    use wasm_bindgen::JsCast;
    use wasm_bindgen_futures::JsFuture;

    pub async fn fetch_json<T: DeserializeOwned>(
        cx: &ApiContext,
        method: &str,
        path: &str,
        body: Option<&(impl Serialize + ?Sized)>,
    ) -> Result<T, ApiError> {
        let window = web_sys::window().ok_or_else(|| ApiError::Network("no window".into()))?;
        let opts = web_sys::RequestInit::new();
        opts.set_method(method);
        if let Some(b) = body {
            let json = serde_json::to_string(b).map_err(|e| ApiError::Decode(e.to_string()))?;
            opts.set_body(&json.into());
        }
        let url = format!("{}{}", cx.base_url, path);
        let req = web_sys::Request::new_with_str_and_init(&url, &opts)
            .map_err(|e| ApiError::Network(format!("{e:?}")))?;
        let headers = req.headers();
        let _ = headers.set("content-type", "application/json");
        if !cx.id_token.is_empty() {
            let _ = headers.set("authorization", &format!("Bearer {}", cx.id_token));
        }
        let resp_value = JsFuture::from(window.fetch_with_request(&req))
            .await
            .map_err(|e| ApiError::Network(format!("{e:?}")))?;
        let resp: web_sys::Response = resp_value
            .dyn_into()
            .map_err(|_| ApiError::Network("not a Response".into()))?;
        let status = resp.status();
        let text = JsFuture::from(
            resp.text()
                .map_err(|e| ApiError::Network(format!("{e:?}")))?,
        )
        .await
        .map_err(|e| ApiError::Network(format!("{e:?}")))?
        .as_string()
        .unwrap_or_default();

        if !(200..300).contains(&status) {
            return Err(ApiError::Status(status as u16, text));
        }
        if text.is_empty() {
            serde_json::from_str("null").map_err(|e| ApiError::Decode(e.to_string()))
        } else {
            serde_json::from_str(&text).map_err(|e| ApiError::Decode(e.to_string()))
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod native_impl {
    use super::*;
    pub async fn fetch_json<T: DeserializeOwned>(
        _cx: &ApiContext,
        _method: &str,
        _path: &str,
        _body: Option<&(impl Serialize + ?Sized)>,
    ) -> Result<T, ApiError> {
        Err(ApiError::Network("api::fetch_json only available on wasm32".into()))
    }
}

#[cfg(target_arch = "wasm32")]
pub use web_impl::fetch_json;
#[cfg(not(target_arch = "wasm32"))]
pub use native_impl::fetch_json;
