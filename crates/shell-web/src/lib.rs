// crates/shell-web/src/lib.rs
//! Web shell crate. The same `App` is launched by `main.rs` (wasm) and
//! re-exported for `shell-desktop`.

pub mod contexts;
pub mod route_enum;
pub mod routes;

use dioxus::prelude::*;
use dioxus_router::Router;
use std::sync::Arc;

use crate::contexts::{UserContext, UserContextSignal};
use features_courses::api::{self, ApiContext};

#[component]
pub fn App() -> Element {
    // Auth + ApiContext: read the current Firebase ID token at boot.
    let mut api_ctx_signal = use_signal(|| ApiContext { base_url: String::new(), id_token: String::new() });
    let mut user_ctx_signal: UserContextSignal = use_signal(|| None);
    let mut bootstrapped = use_signal(|| false);

    // Register the 401-retry refresher exactly once (using use_hook).
    use_hook(|| {
        #[cfg(target_arch = "wasm32")]
        {
            use platform_bridge::PlatformBridge;
            let refresh: api::RefreshFn = Arc::new(|| {
                Box::pin(async move {
                    let bridge = platform_bridge::web::WebBridge;
                    bridge
                        .current_id_token()
                        .await
                        .map_err(|e| format!("{e}"))
                })
            });
            api::set_refresh_fn(refresh);
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            // No-op on non-wasm targets — desktop bridge is a follow-up.
        }
    });

    // On first render, bootstrap: try to fetch a token from the bridge.
    // Firebase JS SDK persists state in IndexedDB, so a returning user is
    // still signed in here. If we get a token, populate ApiContext and
    // fetch /v1/me. Otherwise leave both signals at their initial state
    // (router will route to /login).
    use_future(move || async move {
        if *bootstrapped.read() {
            return;
        }
        bootstrapped.set(true);

        #[cfg(target_arch = "wasm32")]
        {
            use platform_bridge::PlatformBridge;
            let bridge = platform_bridge::web::WebBridge;
            match bridge.current_id_token().await {
                Ok(token) => {
                    api_ctx_signal.set(ApiContext {
                        base_url: String::new(),
                        id_token: token,
                    });
                    let cx_for_me = api_ctx_signal.read().clone();
                    match api::get_me(&cx_for_me).await {
                        Ok(dto) => user_ctx_signal.set(Some(UserContext::from_dto(dto))),
                        Err(_) => {
                            // Token was probably stale or /v1/me failed.
                            // Leave api_ctx populated; let the router send to /login.
                            user_ctx_signal.set(None);
                        }
                    }
                }
                Err(_) => {
                    // Not signed in. ApiContext stays empty; router shows /login.
                    user_ctx_signal.set(None);
                }
            }
        }
    });

    // Provide the live signals to the rest of the tree.
    use_context_provider::<Signal<ApiContext>>(|| api_ctx_signal);
    use_context_provider::<UserContextSignal>(|| user_ctx_signal);
    // Bare ApiContext for components that use_context::<ApiContext>() directly
    // (e.g. file_picker::FilePicker). Captured at mount; the 401-retry
    // interceptor handles token refresh internally.
    use_context_provider(|| api_ctx_signal.read().clone());

    rsx! {
        Router::<route_enum::Route> {}
    }
}
