// crates/shell-mobile/src/main.rs
mod route_enum;

use dioxus::prelude::*;
use dioxus_router::Router;
use features_courses::api::{self, ApiContext};
use shell_web::contexts::{UserContext, UserContextSignal};
use std::sync::Arc;

fn main() {
    dioxus::launch(MobileApp);
}

#[component]
fn MobileApp() -> Element {
    // Same provider stack as shell-web's App, plus the native Firebase bootstrap
    // so a signed-in mobile user is restored from the persisted token. On wasm
    // (`dx serve --platform web` of the mobile shell) we fall back to "" + the
    // web bridge; on device this is the native path.
    #[cfg(target_arch = "wasm32")]
    let initial_base_url = String::new();
    #[cfg(not(target_arch = "wasm32"))]
    let initial_base_url = api::native_api_base_url();

    let mut api_ctx_signal = use_signal(|| ApiContext {
        base_url: initial_base_url,
        id_token: String::new(),
    });
    let mut user_ctx_signal: UserContextSignal = use_signal(|| None);
    let mut bootstrapped = use_signal(|| false);

    // Register the 401-retry refresher exactly once.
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

    // Restore a persisted signed-in user at boot.
    use_future(move || async move {
        if *bootstrapped.read() {
            return;
        }
        bootstrapped.set(true);

        #[cfg(not(target_arch = "wasm32"))]
        {
            use platform_bridge::PlatformBridge;
            let bridge = platform_bridge::native::NativeBridge;
            if let Ok(token) = bridge.current_id_token().await {
                if !api_ctx_signal.read().id_token.is_empty() {
                    return;
                }
                let bootstrap_ctx = ApiContext {
                    base_url: api::native_api_base_url(),
                    id_token: token.clone(),
                };
                api_ctx_signal.set(bootstrap_ctx.clone());
                if let Ok(dto) = api::get_me(&bootstrap_ctx).await {
                    if api_ctx_signal.read().id_token == token {
                        user_ctx_signal.set(Some(UserContext::from_dto(dto)));
                    }
                }
            }
        }
    });

    use_context_provider::<Signal<ApiContext>>(|| api_ctx_signal);
    use_context_provider::<UserContextSignal>(|| user_ctx_signal);

    rsx! {
        design_system::KineticsStyles {}
        Router::<route_enum::MobileRoute> {}
    }
}
