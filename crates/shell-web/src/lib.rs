// crates/shell-web/src/lib.rs
//! Web shell crate. The same `App` is launched by `main.rs` (wasm) and
//! re-exported for `shell-desktop`.

pub mod contexts;
pub mod route_enum;
pub mod routes;

use design_system::ToastProvider;
use dioxus::prelude::*;
use dioxus_router::Router;
use std::sync::Arc;

use crate::contexts::UserContext;
use crate::contexts::UserContextSignal;
use features_courses::api;
use features_courses::api::ApiContext;

#[component]
pub fn App() -> Element {
    // Auth + ApiContext: read the current Firebase ID token at boot. On web the
    // base URL is "" (same-origin); on native it must be an absolute URL.
    #[cfg(target_arch = "wasm32")]
    let initial_base_url = String::new();
    #[cfg(not(target_arch = "wasm32"))]
    let initial_base_url = api::native_api_base_url();
    #[allow(unused_mut)]
    let mut api_ctx_signal = use_signal(|| ApiContext {
        base_url: initial_base_url,
        id_token: String::new(),
    });
    #[allow(unused_mut)]
    let mut user_ctx_signal: UserContextSignal = use_signal(|| None);
    let mut bootstrapped = use_signal(|| false);
    // True once the auth bootstrap has resolved (signed-in OR anonymous).
    // The Router is gated on this so route guards never see the transient
    // "no user yet" state and bounce a signed-in user to /login on reload.
    let mut auth_ready = use_signal(|| false);

    // Register the 401-retry refresher exactly once (using use_hook).
    use_hook(|| {
        #[cfg(target_arch = "wasm32")]
        {
            use platform_bridge::PlatformBridge;
            let refresh: api::RefreshFn = Arc::new(|| {
                Box::pin(async move {
                    let bridge = platform_bridge::web::WebBridge;
                    bridge.current_id_token().await.map_err(|e| format!("{e}"))
                })
            });
            api::set_refresh_fn(refresh);
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            use platform_bridge::PlatformBridge;
            let refresh: api::RefreshFn = Arc::new(|| {
                Box::pin(async move {
                    let bridge = platform_bridge::native::NativeBridge;
                    bridge.current_id_token().await.map_err(|e| format!("{e}"))
                })
            });
            api::set_refresh_fn(refresh);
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

            // Dev bypass FIRST: a persisted local-login token is synchronously
            // available and validates in one round-trip, so reloads restore the
            // session deterministically instead of racing Firebase's (possibly
            // slow or never-resolving) auth-state machinery. Stale tokens are
            // cleared and we fall through to the Firebase path.
            if let Some(token) = platform_bridge::web::local_token() {
                let bootstrap_ctx = ApiContext {
                    base_url: String::new(),
                    id_token: token.clone(),
                };
                match api::get_me(&bootstrap_ctx).await {
                    Ok(dto) => {
                        api_ctx_signal.set(bootstrap_ctx);
                        user_ctx_signal.set(Some(UserContext::from_dto(dto)));
                        auth_ready.set(true);
                        return;
                    }
                    Err(_) => {
                        platform_bridge::web::clear_local_token();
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
                        base_url: String::new(),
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
                            // Token was probably stale or /v1/me failed.
                            // Leave api_ctx populated; let the router send to /login.
                            if api_ctx_signal.read().id_token == token {
                                user_ctx_signal.set(None);
                            }
                        }
                    }
                }
                Err(_) => {
                    // No Firebase session and no (valid) local token: anonymous.
                    // ApiContext stays empty; router shows /login.
                    if api_ctx_signal.read().id_token.is_empty() {
                        user_ctx_signal.set(None);
                    }
                }
            }
            auth_ready.set(true);
        }

        #[cfg(not(target_arch = "wasm32"))]
        {
            // Native (desktop/mobile): tokens persist in the OS config dir, so a
            // returning signed-in user is restored here via NativeBridge. Mirrors
            // the wasm logic but with an absolute base URL.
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
                    // Not signed in. Router shows /login.
                    if api_ctx_signal.read().id_token.is_empty() {
                        user_ctx_signal.set(None);
                    }
                }
            }
            auth_ready.set(true);
        }
    });

    // Provide the live signals to the rest of the tree.
    use_context_provider::<Signal<ApiContext>>(|| api_ctx_signal);
    use_context_provider::<UserContextSignal>(|| user_ctx_signal);

    rsx! {
        design_system::KineticsStyles {}
        // Reactive theme/density context for kinetics components. The provider
        // watches the `data-ui-theme` / `data-ui-density` attributes that the
        // boot script and `design_system::apply_theme_preference` set on
        // <html>, so `use_theme_mode()` consumers stay in sync with the CSS.
        design_system::LocaleProvider {
            design_system::kinetics_ui::ThemeProvider {
                ToastProvider {
                    // Hold routing until the auth bootstrap resolves: every route
                    // guard treats "no user" as logged-out, so rendering them
                    // mid-bootstrap bounced signed-in users to /login on reload.
                    if *auth_ready.read() {
                        Router::<route_enum::Route> {}
                    } else {
                        div { class: "app-auth-splash", "aria-busy": "true",
                            span { class: "app-auth-splash-mark", "Aula", span { class: "gold", "Lite" } }
                        }
                    }
                }
            }
        }
    }
}
