// crates/shell-web/src/lib.rs
//! Web shell crate. The same `App` is launched by `main.rs` (wasm) and
//! re-exported for `shell-desktop`.

pub mod contexts;
pub mod route_enum;
pub mod routes;

use dioxus::prelude::*;
use dioxus_router::Router;

use crate::contexts::UserContextSignal;
use features_courses::api::ApiContext;

#[component]
pub fn App() -> Element {
    // Phase 1.5 Task 5 expands this to do real auth/UserContext bootstrap.
    // For now, provide an empty ApiContext + None UserContext so the router
    // mounts and route stubs render.
    let api_ctx = use_signal(|| ApiContext { base_url: String::new(), id_token: String::new() });
    let user_ctx: UserContextSignal = use_signal(|| None);
    use_context_provider::<Signal<ApiContext>>(|| api_ctx);
    use_context_provider::<UserContextSignal>(|| user_ctx);
    use_context_provider(|| api_ctx.read().clone());

    rsx! {
        Router::<route_enum::Route> {}
    }
}
