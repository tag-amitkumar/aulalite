#![cfg(target_arch = "wasm32")]

use async_trait::async_trait;
use wasm_bindgen::prelude::*;

use crate::{BridgeError, PlatformBridge};

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_namespace = ["aula", "fb"], js_name = signIn, catch)]
    async fn js_sign_in(email: &str, password: &str) -> Result<JsValue, JsValue>;

    #[wasm_bindgen(js_namespace = ["aula", "fb"], js_name = signUp, catch)]
    async fn js_sign_up(email: &str, password: &str) -> Result<JsValue, JsValue>;

    #[wasm_bindgen(js_namespace = ["aula", "fb"], js_name = signOut, catch)]
    async fn js_sign_out() -> Result<JsValue, JsValue>;

    #[wasm_bindgen(js_namespace = ["aula", "fb"], js_name = forgot, catch)]
    async fn js_forgot(email: &str) -> Result<JsValue, JsValue>;

    #[wasm_bindgen(js_namespace = ["aula", "fb"], js_name = currentIdToken, catch)]
    async fn js_current_id_token() -> Result<JsValue, JsValue>;

    #[wasm_bindgen(js_namespace = ["aula", "fcm"], js_name = requestToken, catch)]
    async fn js_fcm_request_token() -> Result<JsValue, JsValue>;
}

/// Request an FCM web-push registration token. Drives the JS bridge
/// (`window.aula.fcm.requestToken`) which registers the service worker, asks
/// for notification permission, and fetches a token using the configured VAPID
/// key.
///
/// Returns:
/// - `Ok(Some(token))` — permission granted and a token was issued
/// - `Ok(None)` — push gracefully disabled (no VAPID key / unsupported) or the
///   user denied/dismissed the permission prompt
/// - `Err(_)` — the JS call itself threw (unexpected)
pub async fn fcm_request_token() -> Result<Option<String>, BridgeError> {
    let value = js_fcm_request_token().await?;
    if value.is_null() || value.is_undefined() {
        return Ok(None);
    }
    Ok(value.as_string())
}

pub struct WebBridge;

#[async_trait(?Send)]
impl PlatformBridge for WebBridge {
    async fn current_id_token(&self) -> Result<String, BridgeError> {
        token_from_js(js_current_id_token().await?)
    }

    async fn sign_in_email_password(
        &self,
        email: &str,
        password: &str,
    ) -> Result<String, BridgeError> {
        token_from_js(js_sign_in(email, password).await?)
    }

    async fn sign_up_email_password(
        &self,
        email: &str,
        password: &str,
    ) -> Result<String, BridgeError> {
        token_from_js(js_sign_up(email, password).await?)
    }

    async fn sign_out(&self) -> Result<(), BridgeError> {
        js_sign_out().await?;
        Ok(())
    }

    async fn send_password_reset(&self, email: &str) -> Result<(), BridgeError> {
        js_forgot(email).await?;
        Ok(())
    }
}

impl From<JsValue> for BridgeError {
    fn from(value: JsValue) -> Self {
        BridgeError::Io(format!("{value:?}"))
    }
}

fn token_from_js(value: JsValue) -> Result<String, BridgeError> {
    value
        .as_string()
        .ok_or_else(|| BridgeError::Io("no token".into()))
}
