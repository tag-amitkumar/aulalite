// crates/shell-mobile/src/main.rs
mod route_enum;

use dioxus::prelude::*;
use dioxus_router::Router;
use features_courses::api::ApiContext;
use shell_web::contexts::UserContextSignal;

fn main() {
    dioxus::launch(MobileApp);
}

#[component]
fn MobileApp() -> Element {
    // Same provider stack as shell-web's App, but no Firebase bootstrap (mobile
    // bridge is a follow-up). Routes that need a user will redirect to /login.
    let api_ctx_signal = use_signal(|| ApiContext {
        base_url: String::new(),
        id_token: String::new(),
    });
    let user_ctx_signal: UserContextSignal = use_signal(|| None);

    use_context_provider::<Signal<ApiContext>>(|| api_ctx_signal);
    use_context_provider::<UserContextSignal>(|| user_ctx_signal);
    use_context_provider(|| api_ctx_signal.read().clone());

    rsx! {
        design_system::KineticsStyles {}
        Router::<route_enum::MobileRoute> {}
    }
}
