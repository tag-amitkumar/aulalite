use crate::contexts::{UserContext, UserContextSignal};
use dioxus::prelude::*;
use features_courses::api::{self, ApiContext};
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BootstrapDecision {
    SignedIn,
    Anonymous,
    StaleToken,
}

pub fn decide_bootstrap_outcome(had_token: bool, me_ok: bool) -> BootstrapDecision {
    match (had_token, me_ok) {
        (true, true) => BootstrapDecision::SignedIn,
        (true, false) => BootstrapDecision::StaleToken,
        (false, _) => BootstrapDecision::Anonymous,
    }
}

/// Whether a failed bootstrap `GET /v1/me` means the persisted credential is
/// actually dead. Only a hard rejection from the server (401/403) proves that;
/// a transport/CORS failure, a proxy 5xx during a container restart, or a
/// malformed body must leave the token alone so the normal
/// 401 → refresh → retry path can still recover on the next request.
pub fn should_clear_stored_token(err: &api::ApiError) -> bool {
    matches!(err, api::ApiError::Status(401 | 403, _))
}

pub struct AuthBootstrapState {
    pub api_ctx_signal: Signal<ApiContext>,
    pub user_ctx_signal: UserContextSignal,
    pub auth_ready: Signal<bool>,
}

// Native-only handle to the shared ApiContext signal so the token refresh
// closure can write fresh tokens back. Thread-local by the same
// single-runtime assumption as `api::REFRESH`.
#[cfg(not(target_arch = "wasm32"))]
thread_local! {
    static NATIVE_API_CONTEXT: std::cell::Cell<Option<Signal<ApiContext>>> =
        const { std::cell::Cell::new(None) };
}

#[component]
pub fn AuthSplash() -> Element {
    rsx! {
        div { class: "app-auth-splash", "aria-busy": "true",
            span { class: "app-auth-splash-mark", "Aula", span { class: "gold", "Lite" } }
        }
    }
}

pub fn use_auth_bootstrap() -> AuthBootstrapState {
    #[cfg(target_arch = "wasm32")]
    let initial_base_url = api::web_api_base_url();
    #[cfg(not(target_arch = "wasm32"))]
    let initial_base_url = api::native_api_base_url();

    let mut api_ctx_signal = use_signal(|| ApiContext {
        base_url: initial_base_url,
        id_token: String::new(),
    });
    let mut user_ctx_signal: UserContextSignal = use_signal(|| None);
    let mut bootstrapped = use_signal(|| false);
    let mut auth_ready = use_signal(|| false);

    use_hook(|| {
        // The refresher BOTH fetches a fresh token AND writes it back into
        // the shared ApiContext. Without the write-back, every request fired
        // after a token expiry kept paying the 401 → refresh → retry
        // round-trip (the retry succeeded but nothing ever updated the
        // context signal the next request reads). The signal rides in a Cell
        // because the refresh closure is a bare `Fn`.
        #[cfg(target_arch = "wasm32")]
        {
            use platform_bridge::PlatformBridge;
            let api_for_refresh = std::cell::Cell::new(api_ctx_signal);
            // `api::RefreshFn` is an `Arc` and the closure captures a Dioxus
            // `Signal`, which is neither `Send` nor `Sync`. wasm32 is
            // single-threaded and the refresher never leaves this thread, so
            // the shared-ownership handle is sound here.
            #[allow(clippy::arc_with_non_send_sync)]
            let refresh: api::RefreshFn = Arc::new(move || {
                let api_for_refresh = api_for_refresh.clone();
                Box::pin(async move {
                    let bridge = platform_bridge::web::WebBridge;
                    match bridge.current_id_token().await {
                        Ok(token) => {
                            let mut signal = api_for_refresh.get();
                            let mut ctx = signal.read().clone();
                            if ctx.id_token != token {
                                ctx.id_token = token.clone();
                                signal.set(ctx);
                            }
                            Ok(token)
                        }
                        Err(e) => Err(format!("{e}")),
                    }
                })
            });
            api::set_refresh_fn(refresh);
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            use platform_bridge::PlatformBridge;
            // Native: the shared context rides in thread-local storage (the
            // same single-runtime assumption as `api::REFRESH`) because the
            // Arc-wrapped RefreshFn must stay Send+Sync.
            NATIVE_API_CONTEXT.with(|cell| cell.set(Some(api_ctx_signal)));
            let refresh: api::RefreshFn = Arc::new(|| {
                Box::pin(async move {
                    let bridge = platform_bridge::native::NativeBridge;
                    match bridge.current_id_token().await {
                        Ok(token) => {
                            NATIVE_API_CONTEXT.with(|cell| {
                                if let Some(mut signal) = cell.get() {
                                    let mut ctx = signal.read().clone();
                                    if ctx.id_token != token {
                                        ctx.id_token = token.clone();
                                        signal.set(ctx);
                                    }
                                }
                            });
                            Ok(token)
                        }
                        Err(e) => Err(format!("{e}")),
                    }
                })
            });
            api::set_refresh_fn(refresh);
        }
    });

    use_future(move || async move {
        if *bootstrapped.read() {
            return;
        }
        bootstrapped.set(true);

        #[cfg(target_arch = "wasm32")]
        {
            use platform_bridge::PlatformBridge;
            let bridge = platform_bridge::web::WebBridge;

            if let Some(token) = platform_bridge::web::local_token() {
                let bootstrap_ctx = ApiContext {
                    base_url: api::web_api_base_url(),
                    id_token: token.clone(),
                };
                match api::get_me(&bootstrap_ctx).await {
                    Ok(dto) => {
                        api_ctx_signal.set(bootstrap_ctx);
                        user_ctx_signal.set(Some(UserContext::from_dto(dto)));
                        auth_ready.set(true);
                        return;
                    }
                    Err(err) => {
                        if should_clear_stored_token(&err) {
                            platform_bridge::web::clear_local_token();
                        } else {
                            // Transient failure: keep the credential, stay
                            // signed out for this render, and let the next
                            // request retry through the refresh path.
                            api_ctx_signal.set(bootstrap_ctx);
                            auth_ready.set(true);
                            return;
                        }
                    }
                }
            }

            match bridge.current_id_token().await {
                Ok(token) => {
                    if !api_ctx_signal.read().id_token.is_empty() {
                        auth_ready.set(true);
                        return;
                    }
                    let bootstrap_ctx = ApiContext {
                        base_url: api::web_api_base_url(),
                        id_token: token.clone(),
                    };
                    api_ctx_signal.set(bootstrap_ctx.clone());
                    match api::get_me(&bootstrap_ctx).await {
                        Ok(dto) => {
                            if api_ctx_signal.read().id_token == token {
                                user_ctx_signal.set(Some(UserContext::from_dto(dto)));
                            }
                        }
                        Err(_) => {
                            if api_ctx_signal.read().id_token == token {
                                user_ctx_signal.set(None);
                            }
                        }
                    }
                }
                Err(_) => {
                    if api_ctx_signal.read().id_token.is_empty() {
                        user_ctx_signal.set(None);
                    }
                }
            }
            auth_ready.set(true);
        }

        #[cfg(not(target_arch = "wasm32"))]
        {
            use platform_bridge::PlatformBridge;
            let bridge = platform_bridge::native::NativeBridge;
            match bridge.current_id_token().await {
                Ok(token) => {
                    if !api_ctx_signal.read().id_token.is_empty() {
                        auth_ready.set(true);
                        return;
                    }
                    let bootstrap_ctx = ApiContext {
                        base_url: api::native_api_base_url(),
                        id_token: token.clone(),
                    };
                    api_ctx_signal.set(bootstrap_ctx.clone());
                    match api::get_me(&bootstrap_ctx).await {
                        Ok(dto) => {
                            if api_ctx_signal.read().id_token == token {
                                user_ctx_signal.set(Some(UserContext::from_dto(dto)));
                            }
                        }
                        Err(_) => {
                            if api_ctx_signal.read().id_token == token {
                                user_ctx_signal.set(None);
                            }
                        }
                    }
                }
                Err(_) => {
                    if api_ctx_signal.read().id_token.is_empty() {
                        user_ctx_signal.set(None);
                    }
                }
            }
            auth_ready.set(true);
        }
    });

    use_context_provider::<Signal<ApiContext>>(|| api_ctx_signal);
    use_context_provider::<UserContextSignal>(|| user_ctx_signal);

    AuthBootstrapState {
        api_ctx_signal,
        user_ctx_signal,
        auth_ready,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bootstrap_decision_distinguishes_signed_in_stale_and_anonymous() {
        assert_eq!(
            decide_bootstrap_outcome(true, true),
            BootstrapDecision::SignedIn
        );
        assert_eq!(
            decide_bootstrap_outcome(true, false),
            BootstrapDecision::StaleToken
        );
        assert_eq!(
            decide_bootstrap_outcome(false, true),
            BootstrapDecision::Anonymous
        );
        assert_eq!(
            decide_bootstrap_outcome(false, false),
            BootstrapDecision::Anonymous
        );
    }

    #[test]
    fn only_server_rejection_discards_the_stored_token() {
        let expired = api::ApiError::Status(401, "expired".into());
        let denied = api::ApiError::Status(403, "forbidden".into());
        let gateway = api::ApiError::Status(502, "bad gateway".into());
        let network = api::ApiError::Network("failed to fetch".into());
        let decode = api::ApiError::Decode("expected value".into());
        assert!(should_clear_stored_token(&expired));
        assert!(should_clear_stored_token(&denied));
        // A restarting proxy, a dropped connection, or a garbled body must
        // never cost the user a still-valid credential.
        assert!(!should_clear_stored_token(&gateway));
        assert!(!should_clear_stored_token(&network));
        assert!(!should_clear_stored_token(&decode));
    }

    #[test]
    fn auth_splash_renders_stable_busy_markup() {
        let mut vdom = VirtualDom::new(AuthSplash);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(html.contains("app-auth-splash"), "html: {html}");
        assert!(html.contains("aria-busy=\"true\""), "html: {html}");
        assert!(html.contains("Aula"), "html: {html}");
    }

    #[test]
    fn auth_bootstrap_hook_is_available_to_shells() {
        let hook: fn() -> AuthBootstrapState = super::use_auth_bootstrap;
        let _ = hook;
    }
}
